use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use super::*;
use crate::disk::MemDisk;
use crate::mods::{Manifest, ModCx, ModError};
use crate::script::StartError;
use crate::value::Value;

/// The `"from"` of the mod folder `dir` on `disk`, as the loader reads it (B6: what a trust file's entry must name).
fn disk_from(disk: &dyn Disk, dir: &str) -> String {
    code_mods::from_content(&code_mods::InTree { tree: &exefs::DiskTree(disk), dir: Path::new(dir) })
}

/// The `"from"` of the mod folder `dir` on the real disk.
fn fs_from(dir: &Path) -> String {
    code_mods::from_content(&code_mods::InTree { tree: &code_mods::Fs, dir })
}

#[derive(Default)]
struct Scripts {
    started: Vec<String>,
    stopped: Vec<String>,
    fired: Vec<(u16, Option<String>)>,
    reap: Vec<(ModId, crate::script::Stop)>,
    fail: Option<String>,
    /// What a reload's `check` gives (`None`: the new code compiles).
    check_fails: Option<String>,
    /// What the loader asked, in order: `fire <path> <to>`, `take <id>`, `stop <id>`, `start <id>`.
    calls: Vec<String>,
    /// What `take_kept` gives.
    kept: Vec<(String, Result<crate::value::Json, String>)>,
    /// A mod whose `dev.reloading` listener faults it out.
    faults_on_reloading: Option<String>,
    /// Mods stopped by their faults, waiting for the reap.
    faulted: Vec<String>,
}

impl ScriptHost for Scripts {
    fn start(&mut self, _: &MainThread, _: &mut Services, m: &ScriptMod) -> Result<(), StartError> {
        if self.fail.as_deref() == Some(m.id.as_str()) {
            return Err(StartError("its entry threw".into()));
        }
        self.started.push(m.id.to_string());
        self.calls.push(format!("start {}", m.id));
        self.faulted.retain(|f| f != m.id.as_str());
        Ok(())
    }
    fn check(&mut self, m: &ScriptMod) -> Result<(), String> {
        self.calls.push(format!("check {}", m.id));
        self.check_fails.clone().map_or(Ok(()), Err)
    }
    fn frame_begin(&mut self, _: &MainThread, _: u64) {}
    fn fire(&mut self, _: &MainThread, _: &mut Services, event: u16, _: &Value, to: Option<&ModId>) {
        self.fired.push((event, to.map(ToString::to_string)));
        let path = crate::bindings::EVENTS[usize::from(event)].path;
        if matches!(path, "dev.reloading" | "stopping") {
            let to = to.map_or("all", ModId::as_str);
            self.calls.push(format!("fire {path} {to}"));
            if path == "dev.reloading" && self.faults_on_reloading.as_deref() == Some(to) {
                self.faulted.push(to.to_owned());
                self.reap.push((ModId::new(to), crate::script::Stop::plain("its listener threw 3 times")));
            }
        }
    }
    fn settle(&mut self, _: &MainThread, _: &mut Services) {}
    fn frame_end(&mut self, _: &MainThread) {}
    fn stop(&mut self, _: &MainThread, id: &ModId, why: &str) {
        self.stopped.push(id.to_string());
        self.calls.push(format!("stop {id}"));
        self.reap.push((id.clone(), crate::script::Stop::plain(why)));
    }
    fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
        std::mem::take(&mut self.reap)
    }
    fn take_kept(&mut self, id: &ModId) -> Vec<(String, Result<crate::value::Json, String>)> {
        self.calls.push(format!("take {id}"));
        std::mem::take(&mut self.kept)
    }
    fn stopped(&self, id: &ModId) -> bool {
        self.faulted.iter().any(|f| f == id.as_str())
    }
}

fn no_switch(_: &str) -> Option<String> {
    None
}

fn confined() -> bool {
    true
}

fn not_sandboxed() -> bool {
    false
}

pub(super) fn config(disk: &Arc<MemDisk>, native: &'static [NativeMod]) -> LoaderConfig {
    LoaderConfig {
        disk: Arc::clone(disk) as Arc<dyn Disk>,
        packages: Arc::new(NoPackages),
        game_dir: "/g".into(),
        profile: Some("/p".into()),
        dev_mods: Vec::new(),
        cache_dir: "/g/modcache".into(),
        claysong: Some(Version::new(0, 9, 0)),
        api: (0, 3),
        game_build: None,
        features: Vec::new(),
        system_table: SystemTable::default(),
        native,
        safe_start: false,
        switch: no_switch,
        confined,
        held_why: String::new,
        sandboxed: not_sandboxed,
        trust_request: None,
        systems_off: Vec::new(),
    }
}

fn script_mod(id: &str, perms: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nentry = \"main.js\"\n\
         permissions = [{perms}]\n"
    )
}

/// The services as they are with the Mods tab drawing the permission prompt.
fn prompting(services: &Services) {
    use crate::services::host::{Drawn, Hosts};
    services.set_hosts(Hosts { drawn: Drawn { prompts: true, ..Drawn::default() }, ..Hosts::default() });
}

/// A player's script in a game the sandbox could not confine is held with the sandbox's own reason (what was not
/// confined and what lets it), not a general line.
#[test]
fn a_script_held_by_the_sandbox_says_the_sandboxs_reason() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/lib/mod.toml", script_mod("a/lib", ""));
    disk.put("/p/mods/a/lib/main.js", "");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/lib\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(LoaderConfig {
        confined: || false,
        held_why: || "user namespaces are blocked (sysctl user.max_user_namespaces=0)".to_owned(),
        ..config(&disk, &[])
    });
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    let row = &l.rows()[l.row("a/lib").unwrap()];
    assert_eq!(row.state, State::Cannot);
    assert!(row.why.contains("user.max_user_namespaces=0"), "{}", row.why);
}

#[test]
fn rows_follow_the_list_and_scripts_start_one_a_frame() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/mods/a/lib/mod.toml", script_mod("a/lib", ""));
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/elsewhere/mod.toml", script_mod("b/other", "")); // (directly in mods/: any id)
    disk.put("/p/mods/c/wrong/mod.toml", script_mod("c/right", "")); // (misplaced)
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/hud\",\"on\":true,\"granted\":[\"storage\"]},{\"id\":\"a/lib\",\"on\":true}],\"later\":1}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["a/hud", "a/lib", "b/other", "local/c/wrong", "local/grass"]);
    let state = |l: &Loader, id: &str| l.rows()[l.row(id).unwrap()].state;
    assert_eq!(state(&l, "a/hud"), State::Pending);
    assert_eq!(state(&l, "b/other"), State::Off, "a manifest mod the list does not name is off");
    assert_eq!(state(&l, "local/c/wrong"), State::Broken);
    assert!(l.loads("local/grass"));
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud", "a/lib"], "in load order, one a frame");
    assert_eq!(state(&l, "a/hud"), State::Running);
    let snap = l.tab().snapshot(false);
    assert_eq!(snap.rows.len(), 5);
    assert_eq!(snap.rows[0].note, "Running.");
}

#[test]
fn a_mod_without_its_grant_waits_and_the_prompt_asks() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let r = &l.rows()[0];
    assert_eq!(r.state, State::Waits);
    assert!(r.why.starts_with("it waits for the player to grant: storage."), "{}", r.why);
    let prompt = l.tab().snapshot(false).prompt.clone().expect("the game asks");
    assert_eq!(prompt.mod_id, "a/hud");
    services.perms.borrow().answer(prompt.serial, true);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud"]);
    let written = disk.text("/p/profile.json").unwrap();
    assert!(written.contains("\"granted\": [\"storage\"]"), "{written}");
}

/// A host whose renderer draws no permission prompt (`Drawn::prompts` false): a mod that lacks a grant waits, saying
/// where to grant it, and no prompt waits for an answer that cannot come.
#[test]
fn with_no_prompt_drawn_a_mod_without_its_grant_says_where_to_grant_it() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let r = &l.rows()[0];
    assert_eq!(r.state, State::Waits);
    assert!(r.why.contains("cannot ask"), "{}", r.why);
    assert!(r.why.contains("\"granted\": [\"storage\"]"), "{}", r.why);
    assert!(l.tab().snapshot(false).prompt.is_none(), "no prompt waits for an answer that cannot come");
}

#[test]
fn a_switch_in_the_tab_keeps_what_the_file_holds() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"gone/away\",\"x\":[1]},{\"id\":\"local/trees\",\"on\":true}],\"keep\":true}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/trees".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let text = disk.text("/p/profile.json").unwrap();
    assert_eq!(
        text,
        "{\n  \"mods\": [\n    { \"id\": \"gone/away\", \"on\": true, \"x\": [1] },\n    { \"id\": \"local/trees\", \
         \"on\": false },\n    { \"id\": \"local/grass\", \"on\": true, \"path\": \"mods/grass\" }\n  ],\n  \"keep\": true\n}\n"
    );
    assert_eq!(l.tab().snapshot(false).edits, 1);
}

/// A profile's list (`LONGSHOT_PROFILE`'s `profile.json`): the tab's switch is written under `"on"`, every other key
/// of the profile kept in its place, a manual mod new to it with its `"path"`; its trust file is `trust.json` beside it.
#[test]
fn the_mods_tab_writes_a_profiles_mods() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    disk.put(
        "/p/profile.json",
        "{\"v\": 1, \"name\": \"Ana\", \"mods\": [{\"id\": \"local/trees\", \"on\": true, \"x\": 7}], \"game\": \
         \"/games/game.nup\", \"upscalers\": [\"dlss\"]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert!(l.rows().iter().all(|r| r.enabled), "{:?}", l.rows().iter().map(|r| &r.id).collect::<Vec<_>>());
    l.tab().edit(Edit::Switch { id: "local/trees".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let text = disk.text("/p/profile.json").unwrap();
    assert_eq!(
        text,
        "{\n  \"v\": 1,\n  \"name\": \"Ana\",\n  \"mods\": [\n    { \"id\": \"local/trees\", \"on\": false, \"x\": 7 },\n    \
         { \"id\": \"local/grass\", \"on\": true, \"path\": \"mods/grass\" }\n  ],\n  \"game\": \"/games/game.nup\",\n  \"upscalers\": [\"dlss\"]\n}\n"
    );
    use profile_mods::ProfileMods as _;
    let p = profile_mods::parse(&text).unwrap();
    assert_eq!(
        p.mods().iter().map(|m| (m.id.as_str(), m.on)).collect::<Vec<_>>(),
        [("local/trees", false), ("local/grass", true)]
    );
    assert_eq!(l.cfg.trust_path().as_deref(), Some(Path::new("/p/trust.json")));
    assert_eq!(l.cfg.mods_dir().as_deref(), Some(Path::new("/p/mods")));
}

/// With a channel to the builder, the tab's switches and order go to it (`set_mods`): the entries the profile has, in
/// the tab's order, and the loader writes nothing.
#[test]
fn with_a_list_sink_the_tab_sends_its_switches_and_writes_nothing() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    let profile =
        "{\"v\": 1, \"mods\": [{\"id\": \"local/trees\", \"on\": true}, {\"id\": \"local/grass\", \"on\": true}]}";
    disk.put("/p/profile.json", profile);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let cfg = config(&disk, &[]);
    let mut l = Loader::new(cfg);
    type Sent = Vec<Vec<(String, bool, Option<String>)>>;
    let sent: Arc<std::sync::Mutex<Sent>> = Arc::default();
    let s = Arc::clone(&sent);
    l.set_list_sink(Box::new(move |m| {
        s.lock().unwrap().push(m.to_vec());
        true
    }));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/trees".into(), on: false });
    let mut scripts = Scripts::default();
    l.frame(&main, &mut services, &mut scripts);
    assert_eq!(
        sent.lock().unwrap().last().cloned(),
        Some(vec![("local/trees".to_owned(), false, None), ("local/grass".to_owned(), true, None)])
    );
    assert_eq!(disk.text("/p/profile.json").unwrap(), profile, "the builder writes the profile");
    assert!(!l.tab().snapshot(false).unsaved);
}

/// A profile's file that is not a list is never put aside: it is the launcher's, and more than the list.
#[test]
fn a_profiles_file_that_is_no_list_is_left_as_it_is() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    let bad = "{\"v\": 1, \"name\": \"Ana\", \"mods\": 3}";
    disk.put("/p/profile.json", bad);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/grass".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(disk.text("/p/profile.json").as_deref(), Some(bad));
    assert!(disk.text("/p/profile.json.bad").is_none());
}

/// A row tells the tab its note already says the list is bad (no text matched), and names its folder (no id cut).
#[test]
fn a_rows_note_says_the_bad_list_and_it_names_its_folder() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/My Hook/mod.toml", script_mod("a/hook", ""));
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    let mut folders: Vec<(&str, &str, bool)> =
        snap.rows.iter().map(|r| (r.id.as_str(), r.folder.as_str(), r.list_noted)).collect();
    folders.sort_unstable();
    assert_eq!(folders, [("a/hook", "My Hook", false), ("local/grass", "grass", false)]);
    disk.put("/p/profile.json", "{\"v\": 1, \"mods\": 3}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    assert!(snap.list_bad);
    for r in &snap.rows {
        assert!(r.list_noted && r.note.starts_with("The profile's profile.json is not a list"), "{}", r.note);
    }
}

struct Clock;

impl Mod for Clock {
    fn start(&mut self, _cx: &mut ModCx<'_>) -> Result<(), ModError> {
        Ok(())
    }
}

static CLOCK_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| Manifest {
    id: Cow::Borrowed("system/clock"),
    name: Cow::Borrowed("Clock"),
    version: Cow::Borrowed("1.0.0"),
    permissions: Cow::Borrowed(&["state.read"]),
    sites: Cow::Borrowed(&[]),
    settings: Cow::Borrowed(&[]),
    enabled: Enabled::Always,
    required: false,
});

static CLOCK: [NativeMod; 1] =
    [NativeMod { name: "clock", json: "", parsed: &CLOCK_MANIFEST, ctor: || Box::new(Clock) }];

#[test]
fn native_system_mods_come_first_on_as_their_manifest_says() {
    let disk = Arc::new(MemDisk::new());
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    disk.make_dirs(Path::new("/p"));
    let mut l = Loader::new(config(&disk, &CLOCK));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].id, "system/clock");
    assert!(l.rows()[0].enabled, "no entry in profile.json: on, as its manifest says");
}

#[test]
fn a_native_system_mod_starts_at_the_first_frame() {
    let disk = Arc::new(MemDisk::new());
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &CLOCK));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[0].state, State::Running);
    assert!(s.started.is_empty(), "never through the script host");
    l.tab().edit(Edit::Switch { id: "system/clock".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[0].state, State::Off, "a system mod's switch takes effect at once");
}

/// `system/<name>`, native, with one setting the menu shows (`required`: the player cannot switch it off).
fn lamp_manifest(id: &'static str, required: bool) -> Manifest {
    use crate::settings::{Format, NativeUse, Section, SettingDecl, SettingKind, SettingValue, Store};
    let section = Section { tab: "graphics".into(), heading: "".into(), order: 0, after: None, before: None };
    let decl = SettingDecl {
        key: "glow".into(),
        kind: SettingKind::Toggle,
        default: SettingValue::Bool(true),
        label: "Glow".into(),
        help: "".into(),
        section,
        restart: false,
        preset_exempt: false,
        store: Store::Options,
        legacy_id: None,
        renamed_from: Vec::new(),
        shown_if: None,
        locked_by: None,
        format: Format::PLAIN,
        native: NativeUse::default(),
    };
    Manifest {
        id: Cow::Borrowed(id),
        name: Cow::Borrowed("Lamp"),
        version: Cow::Borrowed("1.0.0"),
        permissions: Cow::Borrowed(&[]),
        sites: Cow::Borrowed(&[]),
        settings: Cow::Owned(vec![decl]),
        enabled: Enabled::Always,
        required,
    }
}

static LAMP_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| lamp_manifest("system/lamp", false));
static LAMP: [NativeMod; 1] = [NativeMod { name: "lamp", json: "", parsed: &LAMP_MANIFEST, ctor: || Box::new(Clock) }];
static PILLAR_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| lamp_manifest("system/pillar", true));
static PILLAR: [NativeMod; 1] =
    [NativeMod { name: "pillar", json: "", parsed: &PILLAR_MANIFEST, ctor: || Box::new(Clock) }];

/// The menu's rows of `id` now.
fn menu_rows_of(services: &Services, id: &str) -> usize {
    let settings = services.settings.borrow();
    settings.publish_menu(&services.storage.borrow());
    settings.menu().rows().iter().filter(|r| r.mod_id == id).count()
}

/// The menu's `glow` row of `id`, its value, when it has one.
fn glow_of(services: &Services, id: &str) -> Option<crate::settings::SettingValue> {
    let settings = services.settings.borrow();
    settings.publish_menu(&services.storage.borrow());
    settings.menu().rows().iter().find(|r| r.mod_id == id && r.key == "glow").map(|r| r.value.clone())
}

/// A script mod's `mod.toml` with one toggle `glow` (on by default) the menu shows, kept in the options file.
fn glow_mod(id: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nentry = \"main.js\"\n\n\
         [[settings]]\nid = \"glow\"\ntype = \"toggle\"\nlabel = \"Glow\"\ndefault = true\nstore = \"options\"\n\
         place = {{ tab = \"graphics\" }}\n"
    )
}

/// Mod `id` (switched off in `profile.json`, or failing its start while `s.fail` names it): no menu row, and never
/// running, from the first frame. Switched on it starts and its row shows; the player's value set then is kept while
/// it is off again (or fails its start), and is the row's once it runs again.
fn rows_follow_the_switch(disk: &Arc<MemDisk>, cfg: LoaderConfig, id: &str, fails: bool) {
    use crate::settings::SettingValue;
    disk.put("/p/profile.json", format!("{{\"v\":1,\"mods\":[{{\"id\":\"{id}\",\"on\":{}}}]}}", fails));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    let mut s = Scripts { fail: fails.then(|| id.to_owned()), ..Scripts::default() };
    l.start(&main, &mut services);
    assert_eq!(glow_of(&services, id), None, "{id}: no row before the first frame");
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let i = l.row(id).expect("its row");
    assert_ne!(l.rows()[i].state, State::Running);
    assert_eq!(glow_of(&services, id), None, "{id}: an off (or failed) mod's rows are not the menu's");
    let switch = |l: &mut Loader, services: &mut Services, s: &mut Scripts, on: bool| {
        l.tab().edit(Edit::Switch { id: id.into(), on });
        l.frame(&main, services, s);
        l.frame(&main, services, s);
    };
    if fails {
        switch(&mut l, &mut services, &mut s, false);
        s.fail = None;
    }
    switch(&mut l, &mut services, &mut s, true);
    assert_eq!(l.rows()[i].state, State::Running, "{id}: {}", l.rows()[i].why);
    assert_eq!(glow_of(&services, id), Some(SettingValue::Bool(true)));
    // (the player sets it, then it goes off: its row goes, its value stays)
    services.settings.borrow().menu().set(id, "glow", SettingValue::Bool(false));
    services.settings.get_mut().fire(&main, services.storage.get_mut(), &[]);
    assert_eq!(glow_of(&services, id), Some(SettingValue::Bool(false)));
    switch(&mut l, &mut services, &mut s, false);
    assert_eq!(glow_of(&services, id), None, "{id}: switched off");
    if fails {
        // (on again, its start failing: still no row)
        s.fail = Some(id.to_owned());
        switch(&mut l, &mut services, &mut s, true);
        assert_ne!(l.rows()[i].state, State::Running);
        assert_eq!(glow_of(&services, id), None, "{id}: a failed start shows no row");
        switch(&mut l, &mut services, &mut s, false);
        s.fail = None;
    }
    switch(&mut l, &mut services, &mut s, true);
    assert_eq!(l.rows()[i].state, State::Running, "{id}: {}", l.rows()[i].why);
    assert_eq!(glow_of(&services, id), Some(SettingValue::Bool(false)), "{id}: the value kept while it was off");
}

/// Two player's mods `profile.json` lists on, running; one switched off while the game runs: that one stops, and the
/// other runs on. (Their rows are made off and the list turns them on: the live switch they start
/// with is the list's, or the first switch's pass would stop every mod the start turned on.)
#[test]
fn a_mod_switched_off_while_the_game_runs_stops_alone() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/one", "a/two"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/one","on":true},{"id":"a/two","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let (one, two) = (l.row("a/one").expect("its row"), l.row("a/two").expect("its row"));
    assert_eq!(l.rows()[one].state, State::Running, "{}", l.rows()[one].why);
    assert_eq!(l.rows()[two].state, State::Running, "{}", l.rows()[two].why);
    l.tab().edit(Edit::Switch { id: "a/two".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.rows()[two].state, State::Running, "a/two: switched off");
    assert_eq!(l.rows()[one].state, State::Running, "a/one runs on: {}", l.rows()[one].why);
}

/// A switch's pass while the game runs starts nothing the start held back: a mod the list turns on whose permission
/// is not granted still waits, unstarted, when another mod is switched off (its live switch is on now, and the pass
/// starts a switched-on mod only through `can_start`'s grants and the confinement's check).
#[test]
fn a_switch_while_the_game_runs_never_starts_a_mod_that_waits_for_its_permissions() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/one/mod.toml", script_mod("a/one", "\"state.read\""));
    disk.put("/p/mods/a/one/main.js", "");
    disk.put("/p/mods/a/two/mod.toml", script_mod("a/two", ""));
    disk.put("/p/mods/a/two/main.js", "");
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/one","on":true},{"id":"a/two","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let (one, two) = (l.row("a/one").expect("its row"), l.row("a/two").expect("its row"));
    assert_eq!(l.rows()[one].state, State::Waits, "a/one waits for state.read: {}", l.rows()[one].why);
    assert_eq!(l.rows()[two].state, State::Running, "{}", l.rows()[two].why);
    l.tab().edit(Edit::Switch { id: "a/two".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.rows()[two].state, State::Running, "a/two: switched off");
    assert_eq!(l.rows()[one].state, State::Waits, "a/one still waits, unstarted: {}", l.rows()[one].why);
    assert!(
        !s.calls.iter().any(|c| c.contains("a/one") && c.starts_with("start")),
        "a/one never started: {:?}",
        s.calls
    );
}

/// In a game the sandbox did not confine, a switch's pass starts no player's script: two listed mods held by the
/// sandbox (`Cannot`), one switched off while the game runs; the other stays held, never started.
#[test]
fn a_switch_in_a_game_not_confined_never_starts_a_held_script() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/one", "a/two"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/one","on":true},{"id":"a/two","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(LoaderConfig { confined: || false, ..config(&disk, &[]) });
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let one = l.row("a/one").expect("its row");
    assert_eq!(l.rows()[one].state, State::Cannot, "held by the sandbox: {}", l.rows()[one].why);
    l.tab().edit(Edit::Switch { id: "a/two".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[one].state, State::Cannot, "a/one still held: {}", l.rows()[one].why);
    assert!(s.started.is_empty() && !s.calls.iter().any(|c| c.starts_with("start")), "nothing started: {:?}", s.calls);
}

#[test]
fn a_native_built_in_mod_switched_off_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    rows_follow_the_switch(&disk, config(&disk, &LAMP), "system/lamp", false);
}

/// A built-in script mod `system/<name>` with [`glow_mod`]'s setting, at the folder the program's embedded copies are read at.
fn system_glow(disk: &Arc<MemDisk>, name: &str) -> LoaderConfig {
    let dir = format!("/g/system_mods/{name}");
    disk.put(format!("{dir}/mod.toml"), glow_mod(&format!("system/{name}")));
    disk.put(format!("{dir}/main.js"), "");
    disk.make_dirs(Path::new("/p"));
    let sha = "0".repeat(64);
    let mut cfg = config(disk, &[]);
    cfg.system_table = SystemTable {
        mods: vec![crate::system::SystemEntry {
            name: name.to_owned().into(),
            sha256: sha.into(),
            on: true,
            always: true,
            required: false,
        }]
        .into(),
        ipc: Vec::new().into(),
    };
    cfg
}

#[test]
fn a_script_built_in_mod_switched_off_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    let cfg = system_glow(&disk, "glow");
    rows_follow_the_switch(&disk, cfg, "system/glow", false);
}

#[test]
fn a_built_in_mod_an_old_option_turned_off_stays_off_until_the_mods_tab_says_otherwise() {
    for (listed, on) in [(None, false), (Some(true), true)] {
        let disk = Arc::new(MemDisk::new());
        let mut cfg = system_glow(&disk, "glow");
        cfg.systems_off = vec!["system/glow".to_owned()];
        if let Some(e) = listed {
            disk.put("/p/profile.json", format!("{{\"v\":1,\"mods\":[{{\"id\":\"system/glow\",\"on\":{e}}}]}}"));
        }
        let main = MainThread::for_tests();
        let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(cfg);
        let mut s = Scripts::default();
        l.start(&main, &mut services);
        l.frame(&main, &mut services, &mut s);
        l.frame(&main, &mut services, &mut s);
        let i = l.row("system/glow").expect("its row");
        assert_eq!(l.rows()[i].enabled, on, "listed {listed:?}");
    }
}

#[test]
fn a_players_mod_switched_off_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/glow/mod.toml", glow_mod("a/glow"));
    disk.put("/p/mods/a/glow/main.js", "");
    rows_follow_the_switch(&disk, config(&disk, &[]), "a/glow", false);
}

#[test]
fn a_players_mod_whose_start_fails_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/glow/mod.toml", glow_mod("a/glow"));
    disk.put("/p/mods/a/glow/main.js", "");
    rows_follow_the_switch(&disk, config(&disk, &[]), "a/glow", true);
}

#[test]
fn a_reload_that_does_not_compile_keeps_the_old_instances_rows() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/glow/mod.toml", glow_mod("a/glow"));
    disk.put("/p/mods/a/glow/main.js", "");
    // (switched on: a mod the profile does not list yet is off, as every other running-mod test's profile says)
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/glow","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let i = l.row("a/glow").expect("its row");
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert!(glow_of(&services, "a/glow").is_some(), "its rows show while it runs");
    s.check_fails = Some("src/main.ts:3:7: Expected `;`".into());
    l.watch().request("a/glow").unwrap();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/glow").unwrap()].state, State::Running, "the old instance runs on");
    assert!(glow_of(&services, "a/glow").is_some(), "and its rows stay");
}

#[test]
fn a_required_built_in_mod_refuses_to_be_switched_off() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"system/pillar","on":false}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &PILLAR));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert!(l.rows()[0].enabled, "profile.json's off is not taken for a required mod");
    assert_eq!(l.rows()[0].state, State::Running, "{}", l.rows()[0].why);
    l.tab().edit(Edit::Switch { id: "system/pillar".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert!(l.rows()[0].enabled);
    assert_eq!(l.rows()[0].state, State::Running, "the Mods tab's switch is refused");
    assert_eq!(menu_rows_of(&services, "system/pillar"), 1);
}

static LOST_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| Manifest {
    id: Cow::Borrowed("system/lost"),
    name: Cow::Borrowed("Lost"),
    version: Cow::Borrowed("1.0.0"),
    permissions: Cow::Borrowed(&["hooks.unsafe"]),
    sites: Cow::Borrowed(&["camera.lens", "lost.step"]),
    settings: Cow::Borrowed(&[]),
    enabled: Enabled::Always,
    required: false,
});

static LOST: [NativeMod; 1] = [NativeMod { name: "lost", json: "", parsed: &LOST_MANIFEST, ctor: || Box::new(Clock) }];

#[test]
fn a_built_in_mod_whose_site_this_build_does_not_place_is_held_with_why() {
    // (a supported build whose tables have no place for one of the mod's sites: the build left the mod out, and the
    // game holds it back saying which; a build the tables do not name holds nothing back: nothing is placed there)
    let disk = Arc::new(MemDisk::new());
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    host_sys::fake::set_build("1.0.0", "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348");
    let mut l = Loader::new(config(&disk, &LOST));
    l.start(&main, &mut services);
    l.frame(&main, &mut services, &mut Scripts::default());
    let row = &l.rows()[0];
    assert_eq!(row.state, State::Held, "{row:?}");
    let why = row.held.clone().unwrap_or_default();
    assert!(why.contains("not available for your game version") && why.contains("lost.step"), "{why}");
    assert!(!why.contains("camera.lens"), "the core's site is placed: {why}");
    host_sys::fake::set_build("1.0.0", "0000000000000000000000000000000000000000");
    let mut l = Loader::new(config(&disk, &LOST));
    l.start(&main, &mut services);
    assert!(l.rows()[0].held.is_none(), "a build the tables do not name");
    host_sys::fake::set_build("", "");
}

#[test]
fn folders_and_their_ids() {
    assert!(folder_matches("hd-grass", "mooki/hd-grass"));
    assert!(folder_matches("mooki/hd-grass", "mooki/hd-grass"));
    assert!(folder_matches("contents/x/mooki/hd-grass", "mooki/hd-grass"));
    assert!(!folder_matches("other/hd-grass", "mooki/hd-grass"));
    assert!(!folder_matches("xmooki/hd-grass", "mooki/hd-grass"));
}

fn files_mod(disk: &MemDisk, name: &str) {
    disk.put(format!("/p/mods/{name}/romfs/x.bin"), "x");
}

#[test]
fn the_scan_needs_no_services_and_the_start_prepares_what_it_chose() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    files_mod(&disk, "grass");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true,\"granted\":[\"storage\"]}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    assert_eq!(snap.rows.len(), 2, "the tab has rows before the first frame");
    assert_eq!(snap.rows[0].id, "a/hud");
    assert_eq!(snap.changed, 0);
    assert!(snap.rows[0].page.as_ref().is_some_and(|p| p.permissions.is_empty()), "no service yet: no permission rows");
    assert_eq!(l.rows()[0].state, State::Pending);
    assert!(l.loads("local/grass"));
    l.scan(); // (once: a second call does nothing)
    assert_eq!(l.rows().len(), 2);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Pending, "granted: it starts at the next frames");
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud"]);
}

#[test]
fn the_old_list_is_never_read() {
    // (the profile's list is the only one: the game folder's mods.json and claysong_mods.txt, the lists before it, are
    // read by neither the game nor the build, and left as they are)
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    disk.put("/g/claysong_mods.txt", "off a\n");
    disk.put("/g/mods.json", "{\"mods\":[{\"id\":\"local/a\",\"enabled\":false}]}");
    disk.put("/g/mods-trust.json", "{\"mods\":[]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.rows()[0].enabled);
    assert!(disk.get("/p/profile.json").is_none());
    assert!(disk.get("/g/claysong_mods.txt").is_some() && disk.get("/g/mods.json").is_some());
    assert_eq!(l.trust_path.as_deref(), Some(Path::new("/p/trust.json")), "never the game folder's trust file");
}

#[test]
fn a_change_of_the_order_or_a_switch_asks_for_a_restart_until_it_is_undone() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    files_mod(&disk, "b");
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    assert_eq!(l.changed(), 0);
    l.tab().edit(Edit::Switch { id: "local/a".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.tab().snapshot(false).changed, 0);
    l.tab().edit(Edit::Switch { id: "local/a".into(), on: true });
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.tab().snapshot(false).changed, 0);
    l.tab().edit(Edit::Move { id: "local/b".into(), up: true });
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.changed(), 0);
}

#[test]
fn no_mods_folder_publishes_an_empty_tab() {
    let disk = Arc::new(MemDisk::new());
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    assert!(snap.rows.is_empty());
    assert_eq!(snap.changed, 0);
    assert!(disk.get("/g/modcache/mods_json.txt").is_none(), "nothing written into the game folder");
}

/// A switch of the build's table names a mod by its id: no `local/` guessed in front of a folder's name, and only a
/// manifest mod is a switch (the builder takes no other mod's ExeFS patches).
#[test]
fn a_switch_names_a_mod_by_its_id() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/a.ips", "AAAA");
    disk.put("/p/mods/a/plain/mod.toml", script_mod("a/plain", ""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/plain\",\"on\":true},{\"id\":\"local/fps\",\"on\":true}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.switch_on("a/plain"), "a manifest mod that is on");
    assert!(!l.switch_on("fps"), "a folder's name is no id");
    assert!(!l.switch_on("local/fps"), "a mod of the emulators' layout is no switch");
    assert!(!l.switch_on("a/gone"), "a mod no longer in the mods folder is off");
}

#[test]
fn a_mods_own_sites_wait_for_the_players_yes_then_for_a_build() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", ""));
    disk.put("/p/mods/a/hook/sites.toml", "[sites.one]\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let hash = format!("sha256:{}", crate::system::hex(&crate::system::sha256(b"[sites.one]\n")));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Held);
    assert!(!l.rows()[0].live, "its code is the start's");
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(row.asks && !row.build);
    assert!(row.warning.contains("a/hook brings code of its own"), "{}", row.warning);
    l.tab().edit(Edit::Accept { id: "a/hook".into() });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let trust = disk.text("/p/trust.json").expect("the yes is kept");
    assert!(trust.contains(&hash), "{trust}");
    assert!(trust.contains(&disk_from(&*disk, "/p/mods/a/hook")), "bound to its copy: {trust}");
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && row.build && row.warning.is_empty());
    assert!(s.started.is_empty(), "held until the game is built with its sites");
    // (the next start, after a build that took its sites as they are)
    disk.put(
        "/g/mod_sites.txt",
        format!("# mod_sites.txt 2: test\na/hook\t{hash}\tone\t3\tworker\tevent\tafter\t0\t-\t-\t-\t\n"),
    );
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Pending);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && !row.build);
}

#[test]
fn an_observe_only_mods_sites_ask_for_no_acceptance_and_show_no_warning() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/watch/mod.toml", script_mod("a/watch", "\"hooks.observe\""));
    disk.put("/p/mods/a/watch/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeHit\"\n");
    disk.put("/p/mods/a/change/mod.toml", script_mod("a/change", "\"hooks.change\""));
    disk.put("/p/mods/a/change/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeHit\"\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/watch\",\"on\":true},{\"id\":\"a/change\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let rows = l.tab().snapshot(false).rows.clone();
    let row = |id: &str| rows.iter().find(|r| r.id == id).unwrap().clone();
    let (watch, change) = (row("a/watch"), row("a/change"));
    assert!(!watch.asks && watch.warning.is_empty(), "observe-only: no acceptance, no warning");
    assert!(watch.build, "its sites still wait for a build that has them");
    assert!(l.rows()[l.row("a/watch").unwrap()].observe_only);
    assert!(change.asks && change.warning.contains("changes the game's code"), "hooks.change: the warning first");
    assert!(!l.rows()[l.row("a/change").unwrap()].observe_only);
    // (the stamp takes its sites with no acceptance, and the trust file is never written for it)
    let stamp = l.mods_stamp();
    assert_eq!(stamp.mods.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a/watch"]);
    assert!(disk.text("/p/trust.json").is_none());
    // (its sites changed: nothing is asked again; only a build that has them as they are now lets it start)
    disk.put("/p/mods/a/watch/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeWrite\"\n");
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let watch = l.tab().snapshot(false).rows.iter().find(|r| r.id == "a/watch").unwrap().clone();
    assert!(!watch.asks && watch.warning.is_empty() && watch.build);
}

#[test]
fn the_prompts_answer_is_an_edit_made_at_the_next_frame() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let serial = l.tab().snapshot(false).prompt.clone().expect("the game asks").serial;
    l.tab().edit(Edit::Answer { serial: serial + 1, allow: true }); // (not the one waiting: ignored)
    l.tab().edit(Edit::Answer { serial, allow: true });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud"]);
}

#[test]
fn the_starts_layers_follow_the_list_and_leave_out_links() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/x.bin", "a's");
    disk.put("/p/mods/a/romfs/UI/only_a.bin", "a");
    disk.put("/p/mods/b/romfs/UI/x.bin", "b's");
    disk.put_symlink("/p/mods/b/romfs/up");
    disk.put("/p/mods/off/romfs/UI/x.bin", "off");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/b\"},{\"id\":\"local/a\"},{\"id\":\"local/off\",\"on\":false}]}",
    );
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    assert_eq!(l.publish_layers(&layers, None, None), 3, "a's two and b's one; not the symlink, not the mod that is off");
    let table = layers.live();
    let x = table.find(&content::layers::key("UI/x.bin")).unwrap();
    assert_eq!(x.served(), Some(Path::new("/p/mods/a/romfs/UI/x.bin")), "the mod lower in the list wins");
    assert_eq!(x.copies().len(), 2);
    assert_eq!(x.top().unwrap().size, 3);
    assert!(table.find("up").is_none());
    assert!(table.find("ui").unwrap().is_dir());
}

#[test]
fn no_romfs_publishes_nothing() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/a.ips", "AAAA");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    assert_eq!(l.publish_layers(&layers, None, None), 0);
    assert!(layers.live().is_empty());
}

#[test]
fn safe_start_finds_no_players_mod_and_writes_nothing() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    disk.make_dirs(Path::new("/u"));
    let mut cfg = config(&disk, &CLOCK);
    cfg.safe_start = true;
    let mut l = Loader::new(cfg);
    l.scan();
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["system/clock"], "an always system mod alone");
    assert!(disk.get("/p/profile.json").is_none(), "read again at the next start, never written");
}

fn one_mod_tested(name: &str) -> Option<String> {
    (name == "HOS_MOD_TESTS").then(|| "/t/hud".into())
}

/// The test mode's mods are the development mods it was given (`CLAYSONG_DEV_MODS`): each on and granted, the
/// profile's own mods not looked at, its list neither read nor written.
#[test]
fn a_test_run_tests_its_development_mods_alone_on_and_granted() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/t/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/mods/other/mod.toml", script_mod("b/other", ""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"b/other\",\"path\":\"mods/other\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut cfg = config(&disk, &[]);
    cfg.switch = one_mod_tested;
    cfg.dev_mods = vec!["/t/hud".into()];
    let mut l = Loader::new(cfg);
    assert!(l.tests_on());
    assert_eq!(l.cfg.list_path(), None, "the profile's list is not the test run's");
    l.start(&main, &mut services);
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["a/hud"], "only the folder tested is looked at");
    assert_eq!(l.test_row(0), TestRow::Starting, "on, though the list does not name it, and granted storage");
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.test_row(0), TestRow::Started { id: "a/hud".into(), root: "/t/hud".into() });
    assert_eq!(l.test_row(1), TestRow::End);
}

// ---- the profile's mods

/// No profile (`LONGSHOT_PROFILE` unset): the system mods alone, nothing read or written.
#[test]
fn no_profile_has_no_players_mods() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    let mut cfg = config(&disk, &CLOCK);
    cfg.profile = None;
    let mut l = Loader::new(cfg);
    l.scan();
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["system/clock"]);
    assert_eq!((l.cfg.list_path(), l.cfg.trust_path(), l.cfg.mods_dir()), (None, None, None));
}

/// A development mod (`CLAYSONG_DEV_MODS`, `mod run`'s) loads beside the profile's mods, on, and a switch of it is
/// never written into the profile's list.
#[test]
fn a_development_mod_loads_and_is_never_the_profiles() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    disk.put("/dev/hud/mod.toml", script_mod("a/hud", ""));
    disk.put(
        "/p/profile.json",
        "{\"v\": 1, \"mods\": [{\"id\": \"local/grass\", \"path\": \"mods/grass\", \"on\": true}]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut cfg = config(&disk, &[]);
    let joined = std::env::join_paths(["/dev/hud", ""]).unwrap();
    cfg.dev_mods = dev_mods(joined.to_str());
    assert_eq!(cfg.dev_mods, [PathBuf::from("/dev/hud")], "an empty part left out");
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let hud = l.row("a/hud").expect("the development mod's row");
    assert!(l.rows()[hud].dev && l.rows()[hud].enabled);
    l.tab().edit(Edit::Switch { id: "local/grass".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let text = disk.text("/p/profile.json").unwrap();
    assert!(text.contains("\"on\": false") && !text.contains("a/hud"), "{text}");
}

/// Without the builder's mod store (`CLAYSONG_MOD_STORE`) there are no source mods: one is left out, its entry kept,
/// and nothing is unpacked or read for it.
#[test]
fn without_the_store_a_source_mod_is_left_out() {
    let list = "{\"mods\": [{\"id\": \"a/hud\", \"version\": \"1.0.0\", \"hash\": \"sha256:aa\", \"on\": true}]}";
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/profile.json", list);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.rows().is_empty(), "no store: left out");
    assert_eq!(disk.text("/p/profile.json").as_deref(), Some(list), "its entry kept");
    assert!(disk.get("/g/modcache/sources/sha256aa/main.js").is_none(), "nothing unpacked");
}

/// The profile's list changed while the game runs (the launcher's, the builder's `set_mods`): a switch it changed is
/// applied, a mod it adds or takes away waits for the next start.
#[test]
fn a_changed_profile_list_switches_its_mods() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    files_mod(&disk, "trees");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/grass\",\"on\":true},{\"id\":\"local/trees\",\"on\":true}]}",
    );
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let now = ModsList::parse(
        b"{\"mods\":[{\"id\":\"local/grass\",\"on\":false},{\"id\":\"new/one\",\"version\":\"1.0.0\",\"hash\":\"h\"}]}",
    )
    .unwrap();
    let grass = l.row("local/grass").unwrap();
    let (switches, later) = l.list_switches(&now);
    assert_eq!(switches, [(grass, false)]);
    assert_eq!(later, ["local/trees", "new/one"]);
}

// ---- hot reload

/// A folder script mod `a/hud` running after two frames, with the services and the script host.
fn running_hud(disk: &Arc<MemDisk>) -> (MainThread, Services, Loader, Scripts) {
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", ""));
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true},{\"id\":\"local/grass\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/hud").unwrap()].state, State::Running);
    s.calls.clear();
    (main, services, l, s)
}

#[test]
fn a_reload_tells_the_mod_takes_its_values_stops_it_and_starts_it_next_frame() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.kept = vec![
        ("count".into(), Ok(crate::value::Json::parse("{\"n\":3}").unwrap())),
        ("socket".into(), Err("the value.s is a function".into())),
    ];
    assert_eq!(l.watch().request("a/hud"), Ok(()));
    l.frame(&main, &mut services, &mut s);
    assert_eq!(
        s.calls,
        ["check a/hud", "fire dev.reloading a/hud", "take a/hud", "stop a/hud"],
        "no stopping at a reload"
    );
    let i = l.row("a/hud").unwrap();
    assert_eq!(l.rows()[i].state, State::Pending, "the reap of the old instance is not a stop");
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls.last().map(String::as_str), Some("start a/hud"), "a new instance at the next frame");
    assert_eq!(l.rows()[i].state, State::Running);
    assert_eq!(s.started, ["a/hud", "a/hud"]);
    let lines: Vec<String> = host_sys::fake::log_lines().into_iter().map(|(_, t)| t).collect();
    assert!(lines.iter().any(|t| t == "script runtime: a/hud: reloading (asked for)"), "{lines:?}");
    assert!(lines.iter().any(|t| t.contains("dev.keep(\"socket\") is not kept across the reload")), "{lines:?}");
}

#[test]
fn a_reload_whose_code_does_not_compile_keeps_the_old_instance_and_shows_why_until_a_fix_reloads() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.check_fails = Some("src/main.ts:3:7: Expected `;`".into());
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls, ["check a/hud"], "not told, not stopped");
    let i = l.row("a/hud").unwrap();
    assert_eq!(l.rows()[i].state, State::Running, "the old instance runs on");
    assert!(l.rows()[i].why.contains("src/main.ts:3:7: Expected `;`"), "{}", l.rows()[i].why);
    let lines: Vec<String> = host_sys::fake::log_lines().into_iter().map(|(_, t)| t).collect();
    assert!(
        lines.iter().any(|t| t.contains("a/hud: not reloaded") && t.contains("the old instance keeps running")),
        "{lines:?}"
    );
    // (fixed: the next reload replaces it, and the error is gone)
    s.check_fails = None;
    s.calls.clear();
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls, ["check a/hud", "fire dev.reloading a/hud", "take a/hud", "stop a/hud", "start a/hud"]);
    assert_eq!(l.rows()[i].state, State::Running);
    assert!(l.rows()[i].why.is_empty());
    assert_eq!(s.started, ["a/hud", "a/hud"]);
}

#[test]
fn a_mod_that_faults_in_its_reloading_listener_stays_stopped_until_asked_again() {
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.faults_on_reloading = Some("a/hud".into());
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls, ["check a/hud", "fire dev.reloading a/hud"], "neither its values taken nor stopped again");
    let i = l.row("a/hud").unwrap();
    assert_eq!(l.rows()[i].state, State::Stopped);
    // (its folder is still watched: the next reload starts it again)
    s.faults_on_reloading = None;
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Running);
    assert_eq!(s.started, ["a/hud", "a/hud"]);
}

#[test]
fn only_a_folder_script_mod_can_be_reloaded() {
    let disk = Arc::new(MemDisk::new());
    let (_main, _services, l, _s) = running_hud(&disk);
    let w = l.watch();
    assert!(w.has("a/hud"));
    assert_eq!(w.request("local/grass"), Err(crate::watch::RequestError::NotWatched("local/grass".into())));
    assert!(w.request("no/such").is_err());
}

#[test]
fn a_mod_turned_off_is_watched_no_more() {
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    l.tab().edit(Edit::Switch { id: "a/hud".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/hud").unwrap()].state, State::Off);
    assert!(!l.watch().has("a/hud"));
}

#[test]
fn shift_f8_reloads_every_watched_folder_mod_once_a_press() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    host_sys::fake::set_key("F8", true);
    host_sys::fake::set_key("Shift", true);
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls.iter().filter(|c| *c == "stop a/hud").count(), 1, "held down: one press");
    assert_eq!(s.started, ["a/hud", "a/hud"]);
}

// ---- the content stage and the merged files

/// The game's files in memory, the host's on the test's disk (a `.zs` kept decoded).
struct DiskRom {
    disk: Arc<MemDisk>,
    game: std::collections::BTreeMap<String, Vec<u8>>,
}

impl content::merge::Rom for DiskRom {
    fn game(&self, rel: &str) -> Option<Vec<u8>> {
        self.game.iter().find(|(k, _)| k.eq_ignore_ascii_case(rel)).map(|(_, v)| v.clone())
    }
    fn game_list(&self, rel: &str) -> Option<Vec<(String, bool)>> {
        let prefix = format!("{rel}/");
        let mut out: Vec<(String, bool)> = Vec::new();
        for k in self.game.keys() {
            let Some(rest) = k.strip_prefix(&prefix) else { continue };
            let (name, is_dir) = rest.split_once('/').map_or((rest, false), |(d, _)| (d, true));
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.to_owned(), is_dir));
            }
        }
        (!out.is_empty()).then_some(out)
    }
    fn game_size(&self, rel: &str) -> Option<u64> {
        self.game(rel).map(|d| d.len() as u64)
    }
    fn host(&self, path: &Path, _zs: bool) -> Option<Vec<u8>> {
        self.disk.get(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.disk.get(path).is_some()
    }
    fn write(&self, path: &Path, data: &[u8], _zs: bool) -> bool {
        path.parent().is_some_and(|p| self.disk.make_dirs(p)) && self.disk.write_atomic(path, data)
    }
}

/// A call host for the stand-in content module's calls.
struct StageHost;

impl crate::call::CallHost for StageHost {
    fn promise(&mut self) -> crate::call::Promise {
        Arc::new(crate::call::Settlements::default()).promise(1)
    }
    fn call_now(&mut self, _cb: crate::value::CallbackId) -> crate::error::ApiResult<Value> {
        Err(crate::error::ApiError::host("none"))
    }
    fn keep(&mut self, _cb: crate::value::CallbackId) {}
    fn release(&mut self, _cb: crate::value::CallbackId) {}
    fn charge(&mut self, _bytes: usize) -> Option<crate::call::HeapCharge> {
        None
    }
    fn fault(&mut self, _at: &str, _what: &str) {}
}

/// A stand-in engine: a content module is lines of `<kind> <declaration's JSON>`, each declared as the module's call
/// would (`throw <why>` fails it).
struct Declares {
    disk: Arc<MemDisk>,
    ran: Vec<String>,
}

impl crate::script::ContentRunner for Declares {
    fn run(&mut self, services: &Services, m: &crate::script::ContentModule<'_>) -> Result<(), String> {
        use crate::bindings::ContentApi;
        self.ran.push(m.id.to_string());
        let text = self.disk.text(m.root.join(m.module)).ok_or("no module")?;
        for line in text.lines() {
            let (kind, def) = line.split_once(' ').unwrap_or((line, ""));
            if kind == "throw" {
                return Err(def.to_owned());
            }
            let mut host = StageHost;
            let mut cx = crate::call::CallCx::elsewhere(crate::call::Context::Content, m.id, &mut host);
            let def = crate::value::Json::parse(def).map_err(|e| e.message)?;
            let r = match kind {
                "item" => ContentApi::item(services, &mut cx, &def).map(drop),
                "patch" => ContentApi::patch(services, &mut cx, &def),
                "sound" => ContentApi::sound(services, &mut cx, &def).map(drop),
                _ => return Err(format!("no kind {kind}")),
            };
            r.map_err(|e| e.message)?;
        }
        Ok(())
    }
}

fn content_mod(disk: &MemDisk, id: &str, module: &str, perms: &str) {
    let dir = format!("/p/mods/{id}");
    disk.put(
        format!("{dir}/mod.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nmultiplayer = \"all\"\n\
             content = \"content.js\"\npermissions = [{perms}]\n"
        ),
    );
    disk.put(format!("{dir}/content.js"), module);
}

fn table(rows: &[&str]) -> Vec<u8> {
    use content::byml::{Dict, Document, Node};
    let rows = rows
        .iter()
        .map(|r| {
            let mut d = Dict::new();
            d.insert("__RowId", Node::string(r));
            d.insert("Size", Node::Int(1));
            Node::Dict(d)
        })
        .collect();
    Document { big_endian: false, version: 7, root: Some(Node::Array(rows)) }.write().unwrap()
}

fn actor_pack(actor: &str) -> Vec<u8> {
    use content::byml::{Dict, Document, Node};
    let mut comps = Dict::new();
    comps.insert("ModelInfoRef", Node::string("?Component/ModelInfo/X.game__component__ModelInfo.bgyml"));
    let mut root = Dict::new();
    root.insert("Components", Node::Dict(comps));
    let param = Document { big_endian: false, version: 7, root: Some(Node::Dict(root)) }.write().unwrap();
    content::sarc::build(&[(&format!("Actor/{actor}.engine__actor__ActorParam.bgyml"), &param)]).unwrap()
}

const ACTOR_INFO: &str = "RSDB/ActorInfo.Product.100.rstbl.byml.zs";

fn boots_game(disk: &Arc<MemDisk>) -> DiskRom {
    let mut game = std::collections::BTreeMap::new();
    game.insert(ACTOR_INFO.to_owned(), table(&["Enemy_Octorok", "Item_Boots_Iron"]));
    game.insert("Pack/Actor/Item_Boots_Iron.pack.zs".to_owned(), actor_pack("Item_Boots_Iron"));
    DiskRom { disk: Arc::clone(disk), game }
}

/// The bytes the layers serve at a path, `None` the game's own.
fn served(layers: &content::layers::Layers, disk: &MemDisk, rel: &str) -> Option<Vec<u8>> {
    layers.live().find(&content::layers::key(rel))?.served().and_then(|p| disk.get(p))
}

#[test]
fn a_content_mod_s_item_is_declared_its_outputs_served_and_its_name_resolves() {
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.has_content_modules());
    assert_eq!(l.content_stage(&mut stage, &mut run, &rom), 1);
    assert_eq!(run.ran, ["mooki/boots"]);
    let id = ModId::new("mooki/boots");
    let name = stage.content_resolve(&id, ":boots").expect("the stage's name");
    assert!(name.starts_with("Item_M") && name.ends_with("_boots"), "{name}");
    // (its outputs served: the new actor's pack, its row in the actor table)
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let pack = served(&layers, &disk, &format!("Pack/Actor/{name}.pack.zs")).expect("its pack is served");
    let param = format!("Actor/{name}.engine__actor__ActorParam.bgyml");
    assert!(!content::sarc::find(&pack, param.as_bytes()).unwrap().is_empty(), "its own ActorParam");
    let rows = served(&layers, &disk, ACTOR_INFO).expect("the table is served patched");
    let doc = content::byml::Document::read(&rows).unwrap();
    let keys: Vec<&str> = (0..3).filter_map(|i| doc.root.as_ref()?.child(i)?.get("__RowId")?.text()).collect();
    assert_eq!(keys.len(), 3, "{keys:?}");
    assert!(keys.contains(&name.as_str()));
    // (the runtime's services are given the declarations at the start: the name resolves there too)
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(services.content_resolve(&ModId::new("other/mod"), "mooki/boots:boots"), Some(name));
    assert_eq!(l.rows()[l.row("mooki/boots").unwrap()].state, State::Content);
}

/// A WAV file of 16-bit mono PCM at `rate`: `frames` samples of a ramp.
fn wav(rate: u32, frames: usize) -> Vec<u8> {
    let data: Vec<u8> = (0..frames).flat_map(|i| ((i as i16).wrapping_mul(64)).to_le_bytes()).collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

/// content.sound: the mod's WAV made the game's stream (its stereo and its loop), a BWAV served in the stream's place.
#[test]
fn a_content_sound_is_made_the_games_stream_and_served() {
    const STREAM: &str = "Sound/Resource/Stream/BGM_Field.bwav";
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/tune", "sound {\"replace\": \"BGM_Field\", \"file\": \"tune.wav\"}", "\"content.add\"");
    disk.put("/p/mods/mooki/tune/tune.wav", wav(24_000, 2400));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/tune\",\"granted\":[\"content.add\"]}]}");
    let mut rom = boots_game(&disk);
    // (the game's stream: stereo, looping from its start)
    let game_pcm = vec![0i16; 2 * 4800];
    rom.game.insert(STREAM.to_owned(), content::assets::bwav::write(&game_pcm, 2, Some(0)).unwrap());
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, &rom), 1);
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let made = served(&layers, &disk, STREAM).expect("the stream is served the mod's");
    let s = content::assets::bwav::stream(STREAM, &made).expect("a stream's BWAV");
    assert_eq!(s, content::assets::bwav::Stream { channels: 2, loops: true }, "the game's channels and loop");
}

#[test]
fn the_plan_is_kept_and_a_start_with_the_same_files_runs_no_module() {
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let start = |run: &mut Declares| {
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        assert_eq!(l.content_stage(&mut stage, run, &rom), 1);
        let out = l.rows()[l.row("mooki/boots").unwrap()].content_out.clone().unwrap();
        (stage.content_resolve(&ModId::new("mooki/boots"), ":boots"), out)
    };
    let (first, out) = start(&mut run);
    let plan = disk.get(out.join("plan.json")).expect("the outputs end with the plan");
    let (again, out2) = start(&mut run);
    assert_eq!(run.ran.len(), 1, "the kept plan is used: the module is not run again");
    assert_eq!(first, again, "a kept plan's names resolve as the module's own");
    assert_eq!(out, out2);
    assert_eq!(disk.get(out2.join("plan.json")), Some(plan));
    // (a changed module runs again)
    disk.put("/p/mods/mooki/boots/content.js", "item {\"id\": \"shoes\", \"from\": \"Item_Boots_Iron\"}");
    start(&mut run);
    assert_eq!(run.ran.len(), 2);
}

#[test]
fn a_content_module_that_fails_or_lacks_its_grant_adds_nothing() {
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "a/fails", "throw it broke", "\"content.add\"");
    content_mod(&disk, "a/ungranted", "item {\"id\": \"x\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/fails\",\"granted\":[\"content.add\"]},{\"id\":\"a/ungranted\"}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    assert_eq!(l.content_stage(&mut stage, &mut run, &rom), 0);
    assert_eq!(run.ran, ["a/fails"], "a module whose permissions are not granted is not run");
    assert!(!stage.content_staged(), "nothing of a failed module is kept");
    assert!(l.rows().iter().all(|r| r.content_out.is_none()));
}

#[test]
fn a_mods_patches_folder_rebalances_a_served_file() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "tougher");
    disk.put(
        "/p/mods/tougher/patches/octorok.json",
        "{\"target\": \"RSDB/ActorInfo.Product.100.rstbl.byml.zs\", \"rows\": [{\"op\": \"set\", \"key\": \"Enemy_Octorok\", \"path\": \"Size\", \"value\": 3}]}",
    );
    let rom = boots_game(&disk);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let rows = served(&layers, &disk, ACTOR_INFO).expect("the table is served patched");
    let doc = content::byml::Document::read(&rows).unwrap();
    let octorok = doc.root.as_ref().unwrap().child(0).unwrap();
    assert_eq!(octorok.get("Size"), Some(&content::byml::Node::Int(3)));
    // (without the game's files, nothing is applied)
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, None, None);
    assert_eq!(served(&layers, &disk, ACTOR_INFO), None);
}

// ---- hot reload's rebuild of the layers

/// The game's parts a rebuild needs, over the test's disk and layers.
struct TestLayers {
    layers: &'static content::layers::Layers,
    rom: DiskRom,
}

impl super::LayersHost for TestLayers {
    fn layers(&self) -> &content::layers::Layers {
        self.layers
    }
    fn rom(&self) -> &dyn content::merge::Rom {
        &self.rom
    }
    fn sizes(&self) -> Option<&dyn content::restbl::SizeHost> {
        None
    }
    fn dev_mode(&self) -> bool {
        false
    }
    fn stage(&self, loader: &mut Loader, id: &str) -> bool {
        let mut stage = Services::for_tests(Arc::clone(&self.rom.disk) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&self.rom.disk), ran: Vec::new() };
        loader.content_stage_one(&mut stage, &mut run, &self.rom, id)
    }
}

#[test]
fn a_changed_folder_rebuilds_the_layers_while_the_game_runs() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/x.bin", "one");
    disk.put("/p/mods/a/romfs/UI/kept.bin", "same");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let rom = DiskRom { disk: Arc::clone(&disk), game: std::collections::BTreeMap::new() };
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom }));
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"one"[..]));
    // (the game opened it in this map: a change of it offers the map's reload)
    let _ = LAYERS.resolve("UI/x.bin");
    disk.put("/p/mods/a/romfs/UI/x.bin", "three");
    disk.put("/p/mods/a/romfs/UI/new.bin", "added");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let offered = crate::services::reload::RELOAD.offer().paths;
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), Some(2), "the changed file and the new one");
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"three"[..]), "served anew from its next load");
    assert_eq!(served(&LAYERS, &disk, "UI/new.bin").as_deref(), Some(&b"added"[..]));
    assert!(crate::services::reload::RELOAD.offer().paths > offered, "the map's reload is offered");
    // (the Mods tab switched a mod since the start: the change waits for the next start)
    l.tab().edit(Edit::Switch { id: "local/a".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    disk.put("/p/mods/a/romfs/UI/gone.bin", "x");
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), None);
    assert!(served(&LAYERS, &disk, "UI/gone.bin").is_none(), "the start's layers stay as they were");
    assert!(served(&LAYERS, &disk, "UI/x.bin").is_some());
}

/// The start read a size table, and the rebuild cannot check against it (here: the host has no sizes): every changed
/// file is held to the next start, none served anew.
#[test]
fn a_size_table_that_cannot_be_checked_holds_every_changed_file() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/x.bin", "one");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let rom = DiskRom { disk: Arc::clone(&disk), game: std::collections::BTreeMap::new() };
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.start_sizes = Some(None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom }));
    disk.put("/p/mods/a/romfs/UI/x.bin", "three");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), Some(0), "held, not served anew");
}

/// Windows: a mod's folder is one path whichever separators and letter case name it. The watch hands the changed
/// folders over with `/` between their names (`watch.rs`'s `slashes`); a row's path is the profile's, joined with `\`.
#[cfg(windows)]
#[test]
fn a_folder_is_the_same_path_with_either_separator_on_windows() {
    let row = Path::new(r"C:\Users\p\Claysong\profile\mods\mooki\boots");
    assert!(same_path(row, Path::new("C:/Users/p/Claysong/profile/mods/mooki/boots")), "the watch's form");
    assert!(same_path(row, Path::new(r"c:\users\p\claysong\Profile\MODS\mooki\boots")), "another case");
    assert!(same_path(Path::new("/p/mods\\mooki\\boots"), Path::new("/p/mods/mooki/boots")), "the tests' form");
    assert!(!same_path(row, Path::new("C:/Users/p/Claysong/profile/mods/mooki/boot")), "another folder");
}

#[test]
fn a_content_mods_changed_module_runs_again_and_its_outputs_are_served() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, &rom), 1);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let first = services.content_resolve(&ModId::new("x/y"), "mooki/boots:boots").unwrap();
    // (a second item: the module runs again, and its new actor's pack is served)
    disk.put(
        "/p/mods/mooki/boots/content.js",
        "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}\nitem {\"id\": \"more\", \"from\": \"Item_Boots_Iron\"}",
    );
    assert!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/mooki/boots")]).is_some_and(|n| n > 0));
    let more = services.content_resolve(&ModId::new("x/y"), "mooki/boots:more").expect("its new declaration resolves");
    assert_eq!(services.content_resolve(&ModId::new("x/y"), "mooki/boots:boots"), Some(first));
    assert!(served(&LAYERS, &disk, &format!("Pack/Actor/{more}.pack.zs")).is_some(), "its pack served anew");
}

#[test]
fn a_mods_sites_the_build_could_not_place_hold_it_with_the_builds_reason() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", ""));
    disk.put("/p/mods/a/hook/sites.toml", "format = 1\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let hash = code_hash(&[("sites.toml".into(), b"format = 1\n".to_vec())]);
    assert_eq!(hash, format!("sha256:{}", crate::system::hex(&crate::system::sha256(b"format = 1\n"))));
    let from = disk_from(&*disk, "/p/mods/a/hook");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/hook\",\"from\":\"{from}\",\"accepted\":\"{hash}\"}}]}}"),
    );
    disk.put(
        "/g/mod_sites.txt",
        format!("# mod_sites.txt 2: test\na/hook\t{hash}\tone\t-\tworker\tevent\tafter\t0\t-\t-\t-\tone: not found in this game's code\n"),
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Held);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && !row.build, "accepted, and built as it is: no build would change it");
    assert!(row.note.contains("not available for your game version: one: not found"), "{}", row.note);
}

#[test]
fn a_manifest_mods_exefs_is_its_code_under_the_permission_exefs() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/code/mod.toml", script_mod("a/code", "\"exefs\""));
    disk.put("/p/mods/a/code/exefs/E0.ips", "PATCHEOF");
    disk.put("/p/mods/a/bare/mod.toml", script_mod("a/bare", ""));
    disk.put("/p/mods/a/bare/exefs/E0.ips", "PATCHEOF");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/code\",\"on\":true},{\"id\":\"a/bare\",\"on\":true}]}");
    let hash = code_hash(&[("exefs/E0.ips".into(), b"PATCHEOF".to_vec())]);
    let main = MainThread::for_tests();
    let start = |disk: &Arc<MemDisk>| {
        let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(disk, &[]));
        l.start(&main, &mut services);
        l
    };
    let l = start(&disk);
    let rows = l.tab().snapshot(false).rows.clone();
    assert!(rows[0].asks, "its patches are its code: the warning first");
    assert!(!rows[1].asks && l.rows()[1].code_hash.is_none(), "without the permission its exefs/ is not its code");
    // (B6: an entry bound to no copy counts for nothing)
    disk.put("/p/trust.json", format!("{{\"mods\":[{{\"id\":\"a/code\",\"accepted\":\"{hash}\"}}]}}"));
    assert!(start(&disk).tab().snapshot(false).rows[0].asks, "an entry with no from: not accepted");
    let from = disk_from(&*disk, "/p/mods/a/code");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/code\",\"from\":\"{from}\",\"accepted\":\"{hash}\"}}]}}"),
    );
    let l = start(&disk);
    assert!(l.tab().snapshot(false).rows[0].build, "accepted: it waits for a build that takes its patches");
    // (its mod.toml edited: another copy, asked again; back as it was, accepted again)
    disk.put("/p/mods/a/code/mod.toml", format!("{}# edited\n", script_mod("a/code", "\"exefs\"")));
    assert!(start(&disk).tab().snapshot(false).rows[0].asks, "another copy of the id: asked again");
    disk.put("/p/mods/a/code/mod.toml", script_mod("a/code", "\"exefs\""));
    disk.put("/g/exefs_patches.txt", format!("# test\na/code\tE0.ips\t{:08x}\tcode\t\n", fnv32(b"PATCHEOF")));
    let l = start(&disk);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && !row.build, "built in as it is");
    assert_eq!(l.rows()[0].exefs.as_ref().map(|e| e.built), Some(1));
}

#[test]
fn a_mods_code_modules_are_built_in_wait_or_are_left_out_as_the_build_says() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/subsdk0", "AAAA");
    disk.put("/p/mods/fps/exefs/subsdk1", "BBBB");
    disk.put("/p/mods/fps/exefs/subsdk2", "CCCC");
    disk.put(
        "/g/exefs_modules.txt",
        format!(
            "# test\nlocal/fps\tsubsdk0\t{:08x}\tbuilt\t\nlocal/fps\tsubsdk1\t{:08x}\tleft\tit writes instructions\n",
            fnv32(b"AAAA"),
            fnv32(b"BBBB")
        ),
    );
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let fps = &l.rows()[l.row("local/fps").unwrap()];
    let states: Vec<ModuleBuilt> = fps.modules.iter().map(|m| m.state).collect();
    assert_eq!(states, [ModuleBuilt::Built, ModuleBuilt::Left, ModuleBuilt::Waits]);
    let note = modules_note(&fps.modules, true);
    assert!(note.contains("subsdk0: built in") && note.contains("subsdk1: left out: it writes instructions"), "{note}");
    assert!(note.contains("subsdk2: waits for a build"), "{note}");
    // (the tab: a line of their own on its page, counted in what it has, not in its note)
    let row = tab::row_of(&l, l.row("local/fps").unwrap(), None);
    assert_eq!(row.modules, note.trim_end());
    assert!(
        row.detail.contains("3 code modules") && !row.note.contains("Code module"),
        "{} / {}",
        row.detail,
        row.note
    );
}

/// A scratch folder on the real disk (the builder's half of a test reads with `std::fs`).
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("api-loader-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_mods_stamp_is_the_builders() {
    let d = scratch("stamp");
    let put = |rel: &str, bytes: &[u8]| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    // (a launcher profile: a sites mod and a manifest mod with sites and ExeFS patches, both accepted; one not accepted;
    // two mods of the emulators' layout, one with ExeFS patches and a code module: the builder stamps and builds
    // manifest mods alone, so neither is in either stamp)
    put("mods/a/sites/mod.toml", script_mod("a/sites", "\"hooks.unsafe\"").as_bytes());
    put("mods/a/sites/sites.toml", b"format = 1\n");
    put("mods/a/code/mod.toml", script_mod("a/code", "\"hooks.unsafe\",\"exefs\"").as_bytes());
    put("mods/a/code/sites.toml", b"format = 1\n# code\n");
    put("mods/a/code/exefs/E0.ips", b"PATCHEOF");
    put("mods/b/asks/mod.toml", script_mod("b/asks", "\"hooks.unsafe\"").as_bytes());
    put("mods/b/asks/sites.toml", b"format = 1\n# asks\n");
    put("mods/files/romfs/x.bin", b"x");
    put("mods/emu/exefs/E1.ips", b"PATCHEOF");
    put("mods/emu/exefs/subsdk9", b"module");
    let hash = |files: &[(&str, &[u8])]| {
        code_hash(&files.iter().map(|(n, b)| ((*n).to_owned(), b.to_vec())).collect::<Vec<_>>())
    };
    let sites = hash(&[("sites.toml", b"format = 1\n")]);
    let code = hash(&[("exefs/E0.ips", b"PATCHEOF"), ("sites.toml", b"format = 1\n# code\n")]);
    put(
        "trust.json",
        format!(
            r#"{{"mods":[{{"id":"a/sites","from":"{}","accepted":"{sites}"}},{{"id":"a/code","from":"{}","accepted":"{code}"}}]}}"#,
            fs_from(&d.join("mods/a/sites")),
            fs_from(&d.join("mods/a/code"))
        )
        .as_bytes(),
    );
    put("profile.json", br#"{"v":1,"mods":[{"id":"a/code","on":true},{"id":"a/sites","on":false}]}"#);
    let game = || {
        let mut l = Loader::new(LoaderConfig {
            disk: Arc::new(crate::disk::OsDisk),
            game_dir: d.clone(),
            profile: Some(d.clone()),
            cache_dir: d.join("modcache"),
            ..config(&Arc::new(MemDisk::new()), &[])
        });
        l.scan();
        l.mods_stamp()
    };
    let builder = || game_files::code_mods::current_stamp(&d, Some(&d), None);
    let s = game();
    assert_eq!(s, builder(), "the game's stamp and the builder's");
    let ids: Vec<&str> = s.mods.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["a/code", "a/sites"], "{s:?}");
    // (switched: the sites mod on, the code mod off: still the same on both sides)
    put("profile.json", br#"{"v":1,"mods":[{"id":"a/code","on":false},{"id":"a/sites","on":true}]}"#);
    let off = game();
    assert_eq!(off, builder());
    assert_eq!(mods_stamp::compare(&s, &off), [mods_stamp::Change::Changed("a/code".into())], "its patches left out");
    std::fs::remove_dir_all(&d).unwrap();
}

/// The scratch folder of [`the_mods_stamp_is_the_builders_for_a_package_and_a_store_pin`]: a profile and a mod store
/// (the loader's switch is a plain fn, so the store's place is a static).
fn code_store() -> &'static PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| scratch("stamp-sources"))
}

fn code_store_switch(name: &str) -> Option<String> {
    (name == crate::store_disk::SWITCH).then(|| code_store().join("store").to_string_lossy().into_owned())
}

/// B9: a packaged mod and a store pin with their own sites are the game's mods with code, so the builder must find
/// them too: both stamps hold them, and agree.
#[test]
fn the_mods_stamp_is_the_builders_for_a_package_and_a_store_pin() {
    let d = code_store().clone();
    let put = |rel: &str, bytes: &[u8]| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    let packed = script_mod("a/packed", "\"hooks.unsafe\"");
    let zip = code_mods::testkit::zip_stored(&[
        ("mod.toml", packed.as_bytes()),
        ("main.js", b""),
        ("sites.toml", b"format = 1\n# packed\n"),
    ]);
    put("mods/packed.lsmod", &zip);
    let store = d.join("store");
    let stored = script_mod("a/stored", "\"hooks.unsafe\",\"exefs\"");
    let input = |p: &str, b: &[u8]| mod_store::Input { path: p.into(), data: mod_store::Data::Bytes(b.to_vec()) };
    let meta = mod_store::Meta {
        id: "a/stored".into(),
        version: "1.0.0".into(),
        source: mod_store::Source::default(),
        expected: None,
    };
    let rec = mod_store::Store::at(&store)
        .put(
            &meta,
            vec![
                input("mod.toml", stored.as_bytes()),
                input("main.js", b""),
                input("sites.toml", b"format = 1\n# stored\n"),
                input("exefs/S0.ips", b"PATCHEOF"),
            ],
            std::time::SystemTime::UNIX_EPOCH,
        )
        .unwrap();
    put(
        "profile.json",
        format!(r#"{{"v":1,"mods":[{{"id":"a/stored","version":"1.0.0","hash":"{}","on":true}}]}}"#, rec.hash)
            .as_bytes(),
    );
    let hash = |files: &[(&str, &[u8])]| {
        code_hash(&files.iter().map(|(n, b)| ((*n).to_owned(), b.to_vec())).collect::<Vec<_>>())
    };
    let p = hash(&[("sites.toml", b"format = 1\n# packed\n")]);
    let st = hash(&[("exefs/S0.ips", b"PATCHEOF"), ("sites.toml", b"format = 1\n# stored\n")]);
    put(
        "trust.json",
        format!(
            r#"{{"mods":[{{"id":"a/packed","from":"{}","accepted":"{p}"}},{{"id":"a/stored","from":"{}","accepted":"{st}"}}]}}"#,
            code_mods::from_content(&code_mods::InFiles(
                &mod_store::PackageFiles::open(&d.join("mods/packed.lsmod"), None).unwrap()
            )),
            code_mods::from_source("a/stored", &rec.source.url)
        )
        .as_bytes(),
    );
    let mut l = Loader::new(LoaderConfig {
        disk: Arc::new(crate::store_disk::StoreDisk::new(Arc::new(crate::disk::OsDisk), &store)),
        packages: Arc::new(crate::loader::ArchivePackages),
        game_dir: d.clone(),
        profile: Some(d.clone()),
        cache_dir: d.join("modcache"),
        switch: code_store_switch,
        ..config(&Arc::new(MemDisk::new()), &[])
    });
    l.scan();
    let game = l.mods_stamp();
    let builder = game_files::code_mods::current_stamp(&d, Some(&d), Some(&store));
    let ids: Vec<&str> = game.mods.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["a/stored", "a/packed"], "{game:?}");
    assert_eq!(game, builder, "the game's stamp and the builder's");
    // (and the build takes both mods' sites)
    let sites: Vec<String> =
        game_files::code_mods::ordered(Some(&d), Some(&store), &game_files::code_mods::Choices::read(Some(&d)))
            .into_iter()
            .filter(|m| m.files.iter().any(|(n, _)| n == "sites.toml"))
            .map(|m| m.id)
            .collect();
    assert_eq!(sites, ["a/stored", "a/packed"]);
    std::fs::remove_dir_all(&d).unwrap();
}

/// A loader started over `disk`, with the frames that take the tab's edits run by `edits`.
fn started(disk: &Arc<MemDisk>, edits: &[Edit]) -> Loader {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    for e in edits {
        l.tab().edit(e.clone());
        l.frame(&main, &mut services, &mut s);
    }
    l
}

#[test]
fn the_mods_tab_asks_for_a_restart_through_the_builder_only_for_code_that_waits_for_a_build() {
    let disk = Arc::new(MemDisk::new());
    // (code patches the build left out while the mod was off; a data-only mod built in behind a switch; a sites mod
    // accepted and built in; one not accepted yet)
    disk.put("/p/mods/code/exefs/C0.ips", "PATCHEOF");
    disk.put("/p/mods/data/exefs/D0.ips", "DATA");
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", "\"hooks.unsafe\""));
    disk.put("/p/mods/a/hook/sites.toml", "format = 1\n");
    disk.put("/p/mods/a/ask/mod.toml", script_mod("a/ask", ""));
    disk.put("/p/mods/a/ask/sites.toml", "format = 2\n");
    let hook = code_hash(&[("sites.toml".into(), b"format = 1\n".to_vec())]);
    let from = disk_from(&*disk, "/p/mods/a/hook");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/hook\",\"from\":\"{from}\",\"accepted\":\"{hook}\"}}]}}"),
    );
    disk.put(
        "/g/mod_sites.txt",
        format!("# mod_sites.txt 2: test\na/hook\t{hook}\tone\t3\tworker\tevent\tafter\t0\t-\t-\t-\t\n"),
    );
    // (and code patches built in behind a switch, their mod off: the build translated their functions both ways)
    disk.put("/p/mods/swcode/exefs/S0.ips", "SWCODE");
    disk.put(
        "/g/exefs_patches.txt",
        format!(
            "# test\nlocal/data\tD0.ips\t{:08x}\tdata\tswitch 0\nlocal/swcode\tS0.ips\t{:08x}\tcode\tswitch 1\n",
            fnv32(b"DATA"),
            fnv32(b"SWCODE")
        ),
    );
    // (each start from this list: the tab writes its edits into it)
    let list = "{\"mods\":[{\"id\":\"local/code\",\"on\":false},{\"id\":\"local/data\",\"on\":true},\
         {\"id\":\"a/hook\",\"on\":true},{\"id\":\"a/ask\",\"on\":true},\
         {\"id\":\"local/swcode\",\"on\":false}]}";
    let started = |edits: &[Edit]| {
        disk.put("/p/profile.json", list);
        started(&disk, edits)
    };
    let l = started(&[]);
    assert!(l.rebuild_needed().is_empty() && l.changed() == 0, "{:?}", l.rebuild_needed());
    let switch = |id: &str, on: bool| Edit::Switch { id: id.into(), on };
    // (a switch, a sites mod, a code mod behind a switch: a restart, but no build)
    let l = started(&[switch("local/data", false), switch("a/hook", false), switch("local/swcode", true)]);
    assert!(l.rebuild_needed().is_empty(), "{:?}", l.rebuild_needed());
    assert_ne!(l.changed(), 0, "the restart question");
    // (code patches turned on: they wait for a build)
    let l = started(&[switch("local/code", true)]);
    assert_eq!(l.rebuild_needed(), ["local/code"]);
    assert_ne!(l.changed(), 0, "the restart question");
    assert_eq!(l.tab().snapshot(false).rebuild, ["local/code"]);
    // (a mod's code accepted: it waits for a build, and the restart is asked though no switch moved)
    let l = started(&[Edit::Accept { id: "a/ask".into() }]);
    let ask = &l.rows()[l.row("a/ask").unwrap()];
    assert_eq!(l.rebuild_needed(), ["a/ask"], "{} {} {}", ask.enabled, ask.asks, ask.waits_build);
    assert_ne!(l.changed(), 0);
}

/// A folder that brings cheats names its folder in the tab (what the cheats system mod lists its cheats under), so its
/// page lists them; a folder without, and a manifest mod, name none.
#[test]
fn a_folder_with_cheats_names_its_folder_for_its_page() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/infinite/cheats/0123456789abcdef.txt", "[Rupees]\n");
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", ""));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let snap = l.tab().snapshot(false);
    let folder = |id: &str| snap.rows.iter().find(|r| r.id == id).map(|r| r.cheats_folder.clone());
    assert_eq!(folder("local/infinite").as_deref(), Some("infinite"));
    assert_eq!(folder("local/grass").as_deref(), Some(""));
    assert_eq!(folder("a/hud").as_deref(), Some(""));
}

#[test]
fn a_mods_code_is_named_by_what_it_has() {
    let f = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(code_parts(&f(&["exefs/E0.ips"]), false), "ExeFS patches", "no hook sites named for patches alone");
    assert_eq!(code_parts(&f(&["sites.toml"]), false), "hook sites (sites.toml)");
    assert_eq!(
        code_parts(&f(&["exefs/E0.ips", "sites.toml"]), true),
        "hook sites (sites.toml), ExeFS patches, code modules"
    );
}

/// The Mods tab's "Has" row lists what the mod has, never its name and version again (the description's).
#[test]
fn the_has_row_lists_what_the_mod_has() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", ""));
    disk.put("/p/mods/a/hud/romfs/x.bin", "x");
    disk.put("/p/mods/a/hud/sites.toml", "format = 1\n");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let i = l.row("a/hud").unwrap();
    let (has, _) = l.texts(i, None);
    assert!(has.contains("Has: a script (main.js), hook sites (sites.toml), RomFS files"), "{has}");
    assert!(!has.contains("1.0.0"), "{has}");
}

/// A confined game with no builder channel cannot keep a yes to a mod's code: the warning says where to accept it,
/// and the Mods tab's Accept keeps nothing.
#[test]
fn a_confined_game_sends_the_player_elsewhere_to_accept_code() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", "\"hooks.unsafe\""));
    disk.put("/p/mods/a/hook/sites.toml", "format = 1\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let mut cfg = config(&disk, &[]);
    cfg.sandboxed = confined;
    let mut l = Loader::new(cfg);
    l.scan();
    assert!(!l.accepts_here());
    let row = l.tab().snapshot(false).rows.iter().find(|r| r.id == "a/hook").unwrap().clone();
    assert!(row.warning.ends_with(ACCEPT_ELSEWHERE), "{}", row.warning);
    l.accept("a/hook");
    assert!(disk.get("/p/trust.json").is_none(), "nothing kept");
    assert!(l.rows()[l.row("a/hook").unwrap()].asks, "still asks");
}

/// The tests' mod store (a real folder: the store is files), made once for the process: `owner/pinned` at 1.2.0 and
/// 1.3.0, each with a script.
fn pin_store() -> &'static (PathBuf, String, String) {
    static STORE: std::sync::OnceLock<(PathBuf, String, String)> = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/tmp")
            .join(format!("api-loader-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |v: &str| {
            let man = script_mod("owner/pinned", "").replace("1.0.0", v);
            let inputs = vec![
                mod_store::Input { path: "mod.toml".into(), data: mod_store::Data::Bytes(man.into_bytes()) },
                mod_store::Input { path: "main.js".into(), data: mod_store::Data::Bytes(v.as_bytes().to_vec()) },
            ];
            let meta = mod_store::Meta {
                id: "owner/pinned".into(),
                version: v.into(),
                source: mod_store::Source { url: "https://example.invalid/r.json".into(), ..Default::default() },
                expected: None,
            };
            mod_store::Store::at(&dir).put(&meta, inputs, std::time::SystemTime::now()).expect("put").hash
        };
        let (a, b) = (put("1.2.0"), put("1.3.0"));
        (dir, a, b)
    })
}

fn pin_switch(name: &str) -> Option<String> {
    (name == crate::store_disk::SWITCH).then(|| pin_store().0.to_string_lossy().into_owned())
}

fn pinned_profile(version: &str, hash: &str) -> String {
    format!(
        "{{\"v\": 1, \"mods\": [{{\"id\": \"owner/pinned\", \"version\": \"{version}\", \"hash\": \"{hash}\", \"on\": true}}, \
         {{\"id\": \"a/dev\", \"path\": \"mods/a/dev\", \"on\": true}}]}}"
    )
}

/// A mod from the store never changes (a new version is a new pin), so the watch leaves it out; a folder mod is
/// watched as before. The builder's `profile_changed` then brings a pin moved to another version: the restart that
/// loads it is offered.
#[test]
fn store_pins_are_not_watched_and_profile_changed_offers_the_new_pin() {
    let (store, v12, v13) = pin_store();
    let mem = Arc::new(MemDisk::new());
    mem.put("/p/mods/a/dev/mod.toml", script_mod("a/dev", ""));
    mem.put("/p/mods/a/dev/main.js", "");
    mem.put("/p/profile.json", pinned_profile("1.2.0", v12));
    let disk: Arc<dyn Disk> = Arc::new(crate::store_disk::StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, store));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut cfg = config(&mem, &[]);
    cfg.disk = disk;
    cfg.switch = pin_switch;
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut scripts = Scripts::default();
    l.frame(&main, &mut services, &mut scripts);
    assert!(scripts.started.contains(&"owner/pinned".to_owned()), "{:?}", scripts.started);
    assert!(l.pinned(&l.rows()[l.row("owner/pinned").unwrap()].path), "its row is a pin");
    assert!(!l.watch.has("owner/pinned"), "a store pin is not");
    assert_eq!(l.tab().snapshot(false).changed, 0);

    // (the builder updated it: the profile pins 1.3.0 now)
    mem.put("/p/profile.json", pinned_profile("1.3.0", v13));
    l.tab().edit(Edit::ProfileChanged);
    l.frame(&main, &mut services, &mut scripts);
    assert_eq!(l.profile_moved, ["owner/pinned"]);
    assert_ne!(l.tab().snapshot(false).changed, 0, "the restart that loads it is offered");
    assert_eq!(mem.text("/p/profile.json").unwrap(), pinned_profile("1.3.0", v13), "nothing written back");

    // (and a switch the builder changed is the row's)
    mem.put(
        "/p/profile.json",
        pinned_profile("1.3.0", v13).replace("\"mods/a/dev\", \"on\": true", "\"mods/a/dev\", \"on\": false"),
    );
    l.tab().edit(Edit::ProfileChanged);
    l.frame(&main, &mut services, &mut scripts);
    assert!(!l.rows()[l.row("a/dev").unwrap()].enabled);
}

/// A disk as the sandbox leaves the profile's `profile.json`: written in place only (a file moved over it would lose
/// the rule that names it, so no stand-in can be made beside it).
struct InPlaceOnly(Arc<MemDisk>);

impl Disk for InPlaceOnly {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
        self.0.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
        self.0.read_inside(root, rel, limit)
    }
    fn list(&self, dir: &Path) -> Option<Vec<crate::disk::Entry>> {
        self.0.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        self.0.kind(path)
    }
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        !path.ends_with("profile.json") && self.0.write_atomic(path, data)
    }
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        self.0.write_in_place(path, data)
    }
    fn rename(&self, from: &Path, to: &Path) -> bool {
        self.0.rename(from, to)
    }
    fn remove_file(&self, path: &Path) -> bool {
        self.0.remove_file(path)
    }
    fn remove_dir(&self, path: &Path) -> bool {
        self.0.remove_dir(path)
    }
    fn make_dirs(&self, path: &Path) -> bool {
        self.0.make_dirs(path)
    }
}

/// The Mods tab's switch of a mod is kept in the profile's `profile.json`, on and off, written in place (a confined
/// game's rule names the file: a stand-in moved over it was refused, and the switch never reached the file).
#[test]
fn the_tabs_switch_reaches_the_profile_written_in_place() {
    let mem = Arc::new(MemDisk::new());
    files_mod(&mem, "code-same");
    mem.put(
        "/p/profile.json",
        "{\"v\": 1, \"mods\": [{\"id\": \"local/code-same\", \"path\": \"mods/code-same\", \"on\": false}]}",
    );
    let disk: Arc<dyn Disk> = Arc::new(InPlaceOnly(Arc::clone(&mem)));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut l = Loader::new(LoaderConfig { disk, ..config(&mem, &[]) });
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for on in [true, false, true] {
        l.tab().edit(Edit::Switch { id: "local/code-same".into(), on });
        l.frame(&main, &mut services, &mut s);
        let text = mem.text("/p/profile.json").unwrap();
        assert!(text.contains(&format!("\"on\": {on}")), "{on}: {text}");
    }
    // (its own write is no change from outside: nothing to apply)
    let now = ModsList::parse(mem.text("/p/profile.json").unwrap().as_bytes()).unwrap();
    assert_eq!(l.list_switches(&now), (Vec::new(), Vec::new()));
}

#[test]
fn a_folder_named_off_is_left_out_and_said() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    files_mod(&disk, "-b");
    files_mod(&disk, "_c");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.rows().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["local/a"]);
    let skipped: Vec<&str> = l.skipped().iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(skipped, ["-b", "_c"]);
    assert!(l.skipped()[0].1.contains("starts with -"));
}

/// A stop by 3 faults, the last at `at`, as the runtime's reap gives it.
fn faults_stop(at: &str, what: &str) -> crate::script::Stop {
    crate::script::Stop {
        why: format!("stopped after 3 faults in a minute; the last, in {at}: {what}"),
        faults: Some(crate::script::FaultStop { count: 3, at: at.into(), what: what.into() }),
    }
}

/// A built-in script mod (system/menu, `always`) at the folder the program's embedded copies are read at.
fn system_menu(disk: &Arc<MemDisk>) -> LoaderConfig {
    disk.put("/g/system_mods/menu/mod.toml", script_mod("system/menu", ""));
    disk.put("/g/system_mods/menu/main.js", "");
    disk.make_dirs(Path::new("/p"));
    let sha = "0".repeat(64);
    let mut cfg = config(disk, &[]);
    cfg.system_table = SystemTable {
        mods: vec![crate::system::SystemEntry {
            name: "menu".into(),
            sha256: sha.into(),
            on: true,
            always: true,
            required: false,
        }]
        .into(),
        ipc: Vec::new().into(),
    };
    cfg
}

#[test]
fn a_built_in_mod_stopped_by_its_faults_starts_again_once_after_a_pause_then_stays_stopped() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(system_menu(&disk));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let i = l.row("system/menu").expect("its row");
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    let fault_out = |s: &mut Scripts| {
        s.faulted.push("system/menu".into());
        s.reap.push((ModId::new("system/menu"), faults_stop("claysong/ui flush", "it ran 5.7 ms of CPU")));
    };
    // (its faults stop it: stopped, and started again by itself once the pause is over, not before)
    fault_out(&mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Stopped);
    host_sys::fake::advance(SYSTEM_RESTART_NS - 1_000_000_000);
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Stopped, "still in its pause");
    host_sys::fake::advance(1_000_000_000);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert_eq!(s.started, ["system/menu", "system/menu"]);
    let lines: Vec<String> = host_sys::fake::log_lines().into_iter().map(|(_, t)| t).collect();
    assert!(
        lines.iter().any(|t| t.contains("system/menu: a built-in mod stopped by its faults: it starts again")),
        "{lines:?}"
    );
    // (stopped by its faults again: it stays stopped for the session, and the menu's fallback shows)
    fault_out(&mut s);
    l.frame(&main, &mut services, &mut s);
    host_sys::fake::advance(10 * SYSTEM_RESTART_NS);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[i].state, State::Stopped);
    assert!(l.rows()[i].why.starts_with("stopped after 3 faults"), "{}", l.rows()[i].why);
    assert_eq!(l.rows()[i].fault_stop.as_ref().map(|f| (f.count, f.at.as_str())), Some((3, "claysong/ui flush")));
    assert_eq!(s.started.len(), 2, "started again once only");
}

fn system_mods_dir(name: &str) -> Option<String> {
    (name == crate::system::DIR_SWITCH).then(|| "/src/mods".to_owned())
}

#[test]
fn the_system_mods_dir_switch_runs_the_sources_and_watches_them_for_reload() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let mut cfg = system_menu(&disk);
    cfg.switch = system_mods_dir;
    // (the checkout's sources, edited since the build: they hash to another tree than the table's)
    disk.put("/src/mods/menu/mod.toml", script_mod("system/menu", ""));
    disk.put("/src/mods/menu/main.js", "edited");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let i = l.row("system/menu").expect("its row");
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert_eq!(l.control_row("system/menu").unwrap().root, Path::new("/src/mods/menu"), "the switch's folder");
    assert!(l.watch().has("system/menu"), "watched as a folder mod");
    // (a reload as a folder mod's: stopped, and started again the next frame from the same folder)
    s.calls.clear();
    assert_eq!(l.watch().request("system/menu"), Ok(()));
    l.frame(&main, &mut services, &mut s);
    assert_eq!(
        s.calls,
        ["check system/menu", "fire dev.reloading system/menu", "take system/menu", "stop system/menu"]
    );
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert_eq!(s.started, ["system/menu", "system/menu"]);
}

#[test]
fn with_no_profile_the_system_mods_dir_is_what_the_watch_covers() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let mut cfg = system_menu(&disk);
    cfg.switch = system_mods_dir;
    cfg.profile = None;
    disk.put("/src/mods/menu/mod.toml", script_mod("system/menu", ""));
    disk.put("/src/mods/menu/main.js", "edited");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("system/menu").unwrap()].state, State::Running);
    assert_eq!(l.watch_root(), Some(PathBuf::from("/src/mods")), "watched with no profile");
    assert!(l.watch().has("system/menu"));
    // (with no profile and the installed copies, nothing is watched)
    let disk = Arc::new(MemDisk::new());
    let mut cfg = system_menu(&disk);
    cfg.profile = None;
    let l = Loader::new(cfg);
    assert_eq!(l.watch_root(), None);
}

#[test]
fn installed_system_mods_are_not_watched() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(system_menu(&disk));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("system/menu").unwrap()].state, State::Running);
    assert!(!l.watch().has("system/menu"));
}

#[test]
fn a_players_mod_stopped_by_its_faults_stays_stopped() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.faulted.push("a/hud".into());
    s.reap.push((ModId::new("a/hud"), faults_stop("the frame", "x")));
    l.frame(&main, &mut services, &mut s);
    host_sys::fake::advance(10 * SYSTEM_RESTART_NS);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[l.row("a/hud").unwrap()].state, State::Stopped);
    assert_eq!(s.started, ["a/hud"]);
}
