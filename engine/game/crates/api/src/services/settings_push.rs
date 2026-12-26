//! The settings host's pushes (`settingsHost.rowsChanged`): which rows a mod watches, what each was last sent, and the
//! game's facts the rows are worked out from, compared step to step so a row is built again only when something it
//! reads moved on.
//!
//! A row is *dirty* in a step when its setting changed (the settings service's rows list swapped, diffed by key), a
//! setting it reads changed, one of the [`Fact`]s it reads moved on, or it joined or left the settings a restart
//! applies. Only dirty rows some mod watches are built again (once for every mod); each is compared with the state
//! that mod last read or was sent, and pushed to it only when that really changed. A steady game
//! builds nothing. What each row reads follows from its data ([`row_deps`]: the facts and settings its `hintWhen`,
//! `textWhen` and the like name, a computed fact by its inputs).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde_json::Value as J;

use crate::call::ModId;
use crate::settings::MenuRow;

/// One thing of the game's, beyond the settings, a row's state reads. Only what some row reads is one: the status's
/// fields that change each frame (the dynamic resolution's scale, the jitter, the microphone's levels) are none, so
/// they move no row on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fact {
    /// Test vibration's status (`LsRendererStatus.vibration`).
    Vibration,
    /// Save my pipeline list's status.
    PipelineList,
    /// Frame generation's maker.
    FgMaker,
    /// Frame generation's makers not offered, and whether it was forced.
    FgUnavailable,
    /// Why DLSS FG makes no frames.
    FgSkip,
    /// The most frames DLSS FG makes here.
    FgMost,
    /// Frame generation's bits (Streamline, its restart, ...).
    FgBits,
    /// Frame generation running at the start.
    FgRunning,
    /// What the DLSS FG through row shows (`dlssg_rules.h` `ThroughRow`).
    FgThrough,
    /// Why DLSS does not run.
    DlssWhy,
    /// Why the picture is SDR with HDR on.
    HdrSdrWhy,
    /// The NFC scan's state.
    NfcScan,
    /// The NFC scan's saved name (hashed).
    NfcScanName,
    /// The rows' bits (a device missing, the filter not needed, a small card, Output device overridden).
    RowBits,
    /// DLSS's preset from the environment.
    DlssEnvPreset,
    /// Whether the microphone test runs (`mic_state`'s low bit).
    MicTesting,
    /// The 3D's size at each Render resolution value (a hash of `render_size`).
    RenderSize,
    /// Set up for a weak laptop applied this run.
    Laptop,
    /// Dynamic resolution's run value.
    DynamicResolution,
    /// The controller the gamepad's inputs are named on.
    PromptFace,
    /// The motion controls' gyro.
    Gyro,
    /// The host's bindings moved (the renderer's serial, and the menu's binds).
    Bindings,
    /// Something read live (the Play recording rows: the host's playback and its folder), moving on each step while the
    /// Insert menu is open and never while it is closed: its rows are built again each step they are watched with the
    /// menu open, and pushed only when they changed.
    Live,
}

/// How many [`Fact`]s there are.
pub(crate) const FACTS: usize = Fact::Live as usize + 1;

/// The facts' values at a step, by [`Fact`].
pub(crate) type Facts = [i64; FACTS];

/// The [`Fact`] a fact's name ([`crate::settings::facts`]) is copied into each step; `None` for one that moves only
/// with the generation (`caps`), never (`env`), with the row (`value`), or a setting's key.
fn fact_of(name: &str) -> Option<Fact> {
    use Fact::*;
    Some(match name {
        "status.vibration" => Vibration,
        "status.pipelineList" => PipelineList,
        "status.fgMaker" => FgMaker,
        "status.fgUnavailable" => FgUnavailable,
        "status.fgSkip" => FgSkip,
        "status.fgMost" => FgMost,
        "status.fgBits" => FgBits,
        "status.fgRunning" => FgRunning,
        "status.fgThrough" => FgThrough,
        "status.dlssWhy" => DlssWhy,
        "status.hdrSdrWhy" => HdrSdrWhy,
        "status.nfcScan" => NfcScan,
        "status.nfcScanName" => NfcScanName,
        "status.rowBits" | "missing" => RowBits,
        "status.dlssEnvPreset" => DlssEnvPreset,
        "status.micTesting" => MicTesting,
        "status.renderSize" => RenderSize,
        "start.laptopApplied" => Laptop,
        "start.dynamicResolution" | "start.known" => DynamicResolution,
        "gyro" => Gyro,
        _ => return None,
    })
}

/// What one row's state reads beyond its own setting: facts, and other settings by key.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct RowDeps {
    /// The facts.
    pub facts: Vec<Fact>,
    /// The settings.
    pub keys: Vec<String>,
}

/// What row `r`'s state reads, from its data (its `hintWhen`, `textWhen`, `lockedWhen`, `hideWhen`, `valueFrom`,
/// `restartWhen`, each computed fact by its inputs) and its kind (a binding's inputs, a device list's missing device).
pub(crate) fn row_deps(r: &MenuRow) -> RowDeps {
    use crate::settings::{facts, when::Rule};
    let mut d = RowDeps::default();
    if matches!(r.kind, crate::settings::SettingKind::Binding { .. }) {
        d.facts.extend([Fact::PromptFace, Fact::Bindings]);
        d.keys.push("button_prompts".to_owned());
    }
    if matches!(r.native.choices_from.as_deref(), Some("audioOutputs" | "monitors" | "microphones")) {
        d.facts.push(Fact::RowBits);
    }
    let n = &r.native;
    let mut names = Vec::new();
    for rules in [&n.hint_when, &n.text_when, &n.locked_when, &n.note_when] {
        Rule::names_of(rules, &mut names);
    }
    for e in [&n.hide_when, &n.restart_when].into_iter().flatten() {
        e.names(&mut names);
    }
    names.extend(n.value_from.iter().cloned());
    for name in names.iter().flat_map(|n| facts::inputs(n)) {
        if let Some(f) = fact_of(&name) {
            if !d.facts.contains(&f) {
                d.facts.push(f);
            }
        } else if !facts::known(&name) && name != r.key && !d.keys.contains(&name) {
            d.keys.push(name);
        }
    }
    d
}

/// Every placed row's [`RowDeps`] by key, for one list of rows.
#[derive(Debug, Default)]
struct DepIndex {
    rows: Option<Arc<Vec<MenuRow>>>,
    by_key: HashMap<String, RowDeps>,
}

impl DepIndex {
    fn of(&mut self, rows: &Arc<Vec<MenuRow>>) -> &HashMap<String, RowDeps> {
        if !self.rows.as_ref().is_some_and(|r| Arc::ptr_eq(r, rows)) {
            self.by_key.clear();
            for r in rows.iter() {
                self.by_key.entry(r.key.clone()).or_insert_with(|| row_deps(r));
            }
            self.rows = Some(Arc::clone(rows));
        }
        &self.by_key
    }
}

/// What the pushes remember between steps.
#[derive(Debug, Default)]
pub(crate) struct Push {
    /// The keys each mod read with `rows()` since the generation last moved on, each with its state as that mod last
    /// read it or was sent it (before its words are looked up). Kept for each mod: one shared state would go stale
    /// while a key has no watcher (a mod restarted, a change and its revert between two reads).
    watched: BTreeMap<ModId, BTreeMap<String, J>>,
    /// The generation the watches are of.
    generation: u64,
    /// The settings service's rows as last seen.
    seen: Option<Arc<Vec<MenuRow>>>,
    /// The facts as last seen (`None` before the first step: every watched row dirty).
    facts: Option<Facts>,
    /// The settings a restart applies, as last seen.
    pending: Vec<String>,
    /// What each row reads, from the rows' data.
    deps: DepIndex,
}

impl Push {
    /// A new generation forgets every watch: each mod reads what it shows again.
    fn at(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.watched.clear();
        }
    }

    /// Mod `id` read `keys` (their states `raw`, in the same order) at `generation`: they are watched from now.
    pub(crate) fn watch(&mut self, id: &ModId, generation: u64, keys: &[&str], raw: &[J]) {
        self.at(generation);
        let w = self.watched.entry(id.clone()).or_default();
        if w.len() + keys.len() > super::settings_host::KEYS_MAX {
            w.clear();
        }
        for (k, j) in keys.iter().zip(raw) {
            w.insert((*k).to_owned(), j.clone());
        }
    }

    /// Whether any mod watches anything.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        self.watched.values().all(BTreeMap::is_empty)
    }

    /// A step: `holders` the mods that may watch (any other's watches forgotten), `rows` the settings service's rows,
    /// `facts` and `pending` now; `build` makes the raw states of the keys given. The rows that really changed, by
    /// mod watching them.
    pub(crate) fn step(
        &mut self,
        generation: u64,
        holders: &[ModId],
        rows: &Arc<Vec<MenuRow>>,
        facts: Facts,
        pending: &[String],
        build: impl FnOnce(&[String]) -> Vec<J>,
    ) -> BTreeMap<ModId, Vec<(String, J)>> {
        self.at(generation);
        self.watched.retain(|id, _| holders.contains(id));
        let changed = self.changed_keys(rows);
        let moved: Vec<Fact> = match &self.facts {
            Some(was) => ALL.iter().copied().filter(|f| was[*f as usize] != facts[*f as usize]).collect(),
            None => ALL.to_vec(),
        };
        let fresh = self.facts.is_none();
        self.facts = Some(facts);
        let restart: BTreeSet<&str> = self
            .pending
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            .symmetric_difference(&pending.iter().map(String::as_str).collect())
            .copied()
            .collect();
        let restart: BTreeSet<String> = restart.into_iter().map(str::to_owned).collect();
        self.pending = pending.to_vec();
        let deps = self.deps.of(rows);
        let all: BTreeSet<&String> = self.watched.values().flat_map(BTreeMap::keys).collect();
        let dirty: Vec<String> = all
            .into_iter()
            .filter(|k| {
                // (a Play recording row: the host's playback, read live)
                let live = super::recordings::owns(k) && moved.contains(&Fact::Live);
                let d = deps.get(k.as_str());
                fresh
                    || live
                    || changed.contains(k.as_str())
                    || restart.contains(k.as_str())
                    || d.is_some_and(|d| d.facts.iter().any(|f| moved.contains(f)))
                    || d.is_some_and(|d| d.keys.iter().any(|c| changed.contains(c)))
            })
            .cloned()
            .collect();
        if dirty.is_empty() {
            return BTreeMap::new();
        }
        let now: HashMap<String, J> = dirty.iter().cloned().zip(build(&dirty)).collect();
        let mut out = BTreeMap::new();
        for (id, keys) in &mut self.watched {
            let mut rows = Vec::new();
            for (k, last) in keys.iter_mut() {
                if let Some(j) = now.get(k)
                    && last != j
                {
                    last.clone_from(j);
                    rows.push((k.clone(), j.clone()));
                }
            }
            if !rows.is_empty() {
                out.insert(id.clone(), rows);
            }
        }
        out
    }

    /// The keys of the settings whose rows changed since the last step (every key of both lists when their shapes
    /// differ).
    fn changed_keys(&mut self, rows: &Arc<Vec<MenuRow>>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        match &self.seen {
            Some(was) if Arc::ptr_eq(was, rows) => {}
            Some(was) if was.len() == rows.len() => {
                for (a, b) in was.iter().zip(rows.iter()) {
                    if a != b {
                        out.insert(a.key.clone());
                        out.insert(b.key.clone());
                    }
                }
            }
            Some(was) => out.extend(was.iter().chain(rows.iter()).map(|r| r.key.clone())),
            None => {}
        }
        self.seen = Some(Arc::clone(rows));
        out
    }
}

/// Every fact, in order.
const ALL: [Fact; FACTS] = {
    use Fact::*;
    [
        Vibration,
        PipelineList,
        FgMaker,
        FgUnavailable,
        FgSkip,
        FgMost,
        FgBits,
        FgRunning,
        FgThrough,
        DlssWhy,
        HdrSdrWhy,
        NfcScan,
        NfcScanName,
        RowBits,
        DlssEnvPreset,
        MicTesting,
        RenderSize,
        Laptop,
        DynamicResolution,
        PromptFace,
        Gyro,
        Bindings,
        Live,
    ]
};

/// The facts of the renderer's status `s` (zeros for none); the rest are the caller's.
pub(crate) fn status_facts(s: Option<&host_sys::settings_connection::LsRendererStatus>, f: &mut Facts) {
    use Fact::*;
    let Some(s) = s else { return };
    let mut put = |fact: Fact, v: i64| f[fact as usize] = v;
    put(Vibration, i64::from(s.vibration));
    put(PipelineList, i64::from(s.pipeline_list));
    put(FgMaker, i64::from(s.fg_maker));
    put(FgUnavailable, i64::from(s.fg_unavailable));
    put(FgSkip, i64::from(s.fg_skip));
    put(FgMost, i64::from(s.fg_most));
    put(FgBits, i64::from(s.fg_bits));
    put(FgRunning, i64::from(s.fg_running));
    put(FgThrough, i64::from(s.fg_through));
    put(DlssWhy, i64::from(s.dlss_why));
    put(HdrSdrWhy, i64::from(s.hdr_sdr_why));
    put(NfcScan, i64::from(s.nfc_scan));
    put(NfcScanName, {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.nfc_scan_name.hash(&mut h);
        i64::from_ne_bytes(h.finish().to_ne_bytes())
    });
    put(RowBits, i64::from(s.row_bits));
    put(DlssEnvPreset, i64::from(s.dlss_env_preset));
    put(MicTesting, i64::from(s.mic_state & 1));
    put(RenderSize, {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.render_size.hash(&mut h);
        i64::from_ne_bytes(h.finish().to_ne_bytes())
    });
    put(Bindings, i64::from(s.binds_serial));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(key: &str, value: i64) -> MenuRow {
        MenuRow {
            mod_id: "system/graphics".into(),
            key: key.into(),
            label: key.into(),
            help: String::new(),
            kind: crate::settings::SettingKind::Toggle,
            section: crate::settings::Section {
                tab: "graphics".to_owned().into(),
                heading: "".into(),
                order: 0,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: crate::settings::SettingValue::Int(value),
            text: String::new(),
            format: crate::settings::Format::PLAIN,
            default: crate::settings::SettingValue::None,
            shown: true,
            locked: String::new(),
            native: declared(key),
        }
    }

    /// Row `key`'s data as Claysong's own mods declare it (none for a key they do not).
    fn declared(key: &str) -> crate::settings::NativeUse {
        use crate::manifest::{Reader, parse_toml};
        thread_local! {
            static ALL: HashMap<String, crate::settings::NativeUse> = {
                let mut all = HashMap::new();
                for m in ["graphics", "audio", "controls", "developer", "gameplay", "hdr"] {
                    let path = format!("{}/../../mods/{m}/mod.toml", env!("CARGO_MANIFEST_DIR"));
                    let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect(m);
                    all.extend(man.settings.into_iter().map(|s| (s.id, s.native)));
                }
                all
            };
        }
        ALL.with(|a| a.get(key).cloned().unwrap_or_default())
    }

    /// A fake game: its rows and facts, and each row's state its value plus the facts it reads, counting the builds.
    struct Game {
        rows: Arc<Vec<MenuRow>>,
        facts: Facts,
        built: Vec<String>,
    }

    impl Game {
        fn new(rows: &[(&str, i64)]) -> Self {
            Self { rows: Arc::new(rows.iter().map(|(k, v)| row(k, *v)).collect()), facts: [0; FACTS], built: vec![] }
        }
        fn set(&mut self, key: &str, v: i64) {
            let mut rows = (*self.rows).clone();
            for r in &mut rows {
                if r.key == key {
                    r.value = crate::settings::SettingValue::Int(v);
                }
            }
            self.rows = Arc::new(rows);
        }
        /// A row's state: its value and its data's texts over the facts (as `settings_host` makes it).
        fn state(&self, key: &str) -> J {
            use crate::settings::when::Rule;
            let Some(r) = self.rows.iter().find(|r| r.key == key) else { return J::Null };
            let int = |r: &MenuRow| match r.value {
                crate::settings::SettingValue::Int(i) => i,
                _ => 0,
            };
            let f = |x: Fact| self.facts[x as usize];
            let b = |x: Fact| u8::try_from(f(x)).unwrap_or(0);
            let st = host_sys::settings_connection::LsRendererStatus {
                vibration: b(Fact::Vibration),
                fg_maker: b(Fact::FgMaker),
                fg_bits: b(Fact::FgBits),
                fg_skip: b(Fact::FgSkip),
                hdr_sdr_why: b(Fact::HdrSdrWhy),
                ..Default::default()
            };
            let setting = |k: &str| self.rows.iter().find(|r| r.key == k).map(int);
            let ctx = crate::settings::facts::Ctx {
                value: int(r),
                status: Some(&st),
                caps: None,
                laptop: false,
                dynamic_resolution: None,
                gyro: i32::try_from(f(Fact::Gyro)).unwrap_or(0),
                missing: false,
                hint: J::Null,
                setting: &setting,
                setting_text: &|_| None,
            };
            let n = &r.native;
            json!({ "value": int(r), "text": Rule::first(&n.text_when, &ctx), "hint": Rule::first(&n.hint_when, &ctx) })
        }
        fn step(&mut self, p: &mut Push, generation: u64, holders: &[ModId]) -> BTreeMap<ModId, Vec<String>> {
            let rows = Arc::clone(&self.rows);
            let facts = self.facts;
            let mut built = vec![];
            let out = p.step(generation, holders, &rows, facts, &[], |keys| {
                built.extend(keys.iter().cloned());
                keys.iter().map(|k| self.state(k)).collect()
            });
            self.built.extend(built);
            out.into_iter().map(|(id, rows)| (id, rows.into_iter().map(|(k, _)| k).collect())).collect()
        }
        fn read(&self, p: &mut Push, id: &ModId, generation: u64, keys: &[&str]) {
            let raw: Vec<J> = keys.iter().map(|k| self.state(k)).collect();
            p.watch(id, generation, keys, &raw);
        }
    }

    fn pushed(pairs: &[(&ModId, &[&str])]) -> BTreeMap<ModId, Vec<String>> {
        pairs.iter().map(|(id, ks)| ((*id).clone(), ks.iter().map(|k| (*k).to_owned()).collect())).collect()
    }

    #[test]
    fn a_write_pushes_exactly_that_row() {
        let menu = ModId::new("system/menu");
        let mut g = Game::new(&[("vsync", 0), ("fov", 70), ("hdr", 0)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["vsync", "fov", "hdr"]);
        assert!(g.step(&mut p, 1, std::slice::from_ref(&menu)).is_empty(), "the first step: as read");
        g.built.clear();
        g.set("vsync", 1);
        assert_eq!(g.step(&mut p, 1, std::slice::from_ref(&menu)), pushed(&[(&menu, &["vsync"])]));
        assert_eq!(g.built, ["vsync"], "only the row written was built again");
    }

    #[test]
    fn a_fact_change_pushes_only_rows_reading_it_and_only_when_their_state_changed() {
        let menu = ModId::new("system/menu");
        let mut g = Game::new(&[("vsync", 0), ("frame_generation", 1), ("test_vibration", 0)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["vsync", "frame_generation", "test_vibration"]);
        g.step(&mut p, 1, std::slice::from_ref(&menu));
        g.built.clear();
        g.facts[Fact::Vibration as usize] = 3;
        assert_eq!(g.step(&mut p, 1, std::slice::from_ref(&menu)), pushed(&[(&menu, &["test_vibration"])]));
        assert_eq!(g.built, ["test_vibration"]);
        g.built.clear();
        // (a fact no watched row reads: nothing built)
        g.facts[Fact::FgSkip as usize] = 4;
        assert!(g.step(&mut p, 1, std::slice::from_ref(&menu)).is_empty());
        assert!(g.built.is_empty(), "Frame generation's text does not read why DLSS FG skips");
        // (one it reads, through fg.running's inputs, that leaves its text as it was: built, not pushed)
        g.facts[Fact::FgBits as usize] = 1;
        assert!(g.step(&mut p, 1, std::slice::from_ref(&menu)).is_empty(), "its state did not change");
        assert_eq!(g.built, ["frame_generation"]);
        // (FSR 3.1 makes the frames at Auto: "Auto (FSR 3.1 FG)")
        g.facts[Fact::FgMaker as usize] = 3;
        assert_eq!(g.step(&mut p, 1, std::slice::from_ref(&menu)), pushed(&[(&menu, &["frame_generation"])]));
    }

    #[test]
    fn a_row_reading_another_setting_is_pushed_when_that_changes() {
        let menu = ModId::new("system/menu");
        let mut g = Game::new(&[("frame_generation", 0), ("frame_generation_by", 0)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["frame_generation_by"]);
        g.step(&mut p, 1, std::slice::from_ref(&menu));
        g.built.clear();
        g.set("frame_generation", 1);
        g.step(&mut p, 1, std::slice::from_ref(&menu));
        assert_eq!(g.built, ["frame_generation_by"], "Frame generation by reads Frame generation");
    }

    #[test]
    fn a_steady_game_pushes_nothing() {
        let menu = ModId::new("system/menu");
        let mut g = Game::new(&[("vsync", 0), ("hdr", 1), ("motion_controls", 1)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["vsync", "hdr", "motion_controls"]);
        g.step(&mut p, 1, std::slice::from_ref(&menu));
        g.built.clear();
        for _ in 0..1000 {
            assert!(g.step(&mut p, 1, std::slice::from_ref(&menu)).is_empty());
        }
        assert!(g.built.is_empty(), "nothing built while nothing moved");
    }

    #[test]
    fn a_new_generation_forgets_the_watches_and_rearms() {
        let menu = ModId::new("system/menu");
        let mut g = Game::new(&[("vsync", 0)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["vsync"]);
        g.step(&mut p, 1, std::slice::from_ref(&menu));
        g.step(&mut p, 2, std::slice::from_ref(&menu));
        assert!(p.idle(), "a new generation: nothing watched");
        g.set("vsync", 1);
        assert!(g.step(&mut p, 2, std::slice::from_ref(&menu)).is_empty(), "not read again: not told");
        g.read(&mut p, &menu, 2, &["vsync"]);
        g.set("vsync", 0);
        assert_eq!(
            g.step(&mut p, 2, std::slice::from_ref(&menu)),
            pushed(&[(&menu, &["vsync"])]),
            "read again: told again"
        );
    }

    #[test]
    fn each_mod_hears_only_the_rows_it_watches() {
        let (menu, other) = (ModId::new("system/menu"), ModId::new("system/overlay"));
        let mut g = Game::new(&[("vsync", 0), ("fov", 70)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["vsync", "fov"]);
        g.read(&mut p, &other, 1, &["vsync"]);
        let both = [menu.clone(), other.clone()];
        g.step(&mut p, 1, &both);
        g.set("vsync", 1);
        g.set("fov", 80);
        g.built.clear();
        assert_eq!(g.step(&mut p, 1, &both), pushed(&[(&menu, &["fov", "vsync"]), (&other, &["vsync"])]));
        assert_eq!(g.built, ["fov", "vsync"], "each row built once for every mod");
        assert!(g.step(&mut p, 1, std::slice::from_ref(&menu)).is_empty());
        assert!(!p.watched.contains_key(&other), "a mod that stopped watches nothing");
    }

    #[test]
    fn a_rows_dependencies_come_from_its_data() {
        let d = |k: &str| row_deps(&row(k, 0));
        assert_eq!(d("vsync"), RowDeps::default(), "no data: its own setting alone");
        assert_eq!(d("hdr").facts, [Fact::HdrSdrWhy]);
        assert!(d("frame_generation_by").keys.contains(&"frame_generation".to_owned()), "through fg.running");
        assert!(d("frame_generation_by").facts.contains(&Fact::DlssWhy));
        assert_eq!(d("sharpness").keys, ["dlss"]);
        assert_eq!(d("test_microphone"), RowDeps { facts: vec![Fact::MicTesting], keys: vec!["microphone".into()] });
        assert!(d("dlss5_preset").keys.contains(&"dlss5_detail".to_owned()), "dlss5.preset by its rows");
        assert!(d("dlss5_preset").keys.contains(&"dlss5_custom".to_owned()));
        assert_eq!(d("sim_turf_actor_preset").keys, crate::settings::sim_turf::ROWS);
        assert_eq!(d("motion_controls").facts, [Fact::Gyro]);
        assert_eq!(d("dynamic_resolution").facts, [Fact::DynamicResolution]);
        assert!(d("threaded_rendering").keys.is_empty(), "env. is no setting");
    }

    #[test]
    fn a_revert_while_no_mod_watched_is_still_told() {
        let (menu, other) = (ModId::new("system/menu"), ModId::new("system/overlay"));
        let mut g = Game::new(&[("vsync", 0)]);
        let mut p = Push::default();
        g.read(&mut p, &menu, 1, &["vsync"]);
        g.step(&mut p, 1, std::slice::from_ref(&menu));
        // (the menu restarts: no watcher; meanwhile VSync goes on, and the overlay reads it so)
        g.step(&mut p, 1, &[]);
        g.set("vsync", 1);
        g.read(&mut p, &other, 1, &["vsync"]);
        g.step(&mut p, 1, std::slice::from_ref(&other));
        // (the menu is back and reads VSync on; then it goes back off within the frame, read by neither)
        g.read(&mut p, &menu, 1, &["vsync"]);
        g.set("vsync", 0);
        let both = [menu.clone(), other.clone()];
        assert_eq!(
            g.step(&mut p, 1, &both),
            pushed(&[(&menu, &["vsync"]), (&other, &["vsync"])]),
            "each told the revert"
        );
    }

    #[test]
    fn a_row_joining_the_restart_list_is_dirty() {
        let menu = ModId::new("system/menu");
        let mut p = Push::default();
        let rows = Arc::new(vec![row("vsync", 0)]);
        p.watch(&menu, 1, &["vsync"], &[json!(0)]);
        p.step(1, std::slice::from_ref(&menu), &rows, [0; FACTS], &[], |k| k.iter().map(|_| json!(0)).collect());
        let out = p.step(1, std::slice::from_ref(&menu), &rows, [0; FACTS], &["vsync".to_owned()], |k| {
            k.iter().map(|_| json!(1)).collect()
        });
        assert_eq!(out[&menu], [("vsync".to_owned(), json!(1))]);
    }
}
