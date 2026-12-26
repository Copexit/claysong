//! The dependency resolver: which enabled mods load, and in which order. Its algorithm, step by step, is
//! `docs/modding/manifest.md#how-the-resolver-decides`; the launcher's resolver follows the same steps, and both
//! pass `game/crates/api/vectors/resolve.json`. Each step decides for every mod at once against the set as it was when the
//! step began, so the answer never depends on the order mods are looked at in.

use crate::manifest::{DepKind, ModManifest, Version};

/// One entry of the list the resolver is given: `profile.json`'s, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListEntry<'a> {
    /// The mod's id.
    pub id: &'a str,
    /// Its switch.
    pub enabled: bool,
    /// A pinned version, `None` for the newest installed.
    pub version: Option<&'a str>,
}

/// What the resolver is given.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// Every mod there, at most one per id and version (a folder before a package).
    pub installed: &'a [&'a ModManifest],
    /// The list, in its order.
    pub list: &'a [ListEntry<'a>],
    /// This Claysong's release.
    pub claysong: Version,
    /// This Claysong's API version, `(major, minor)`.
    pub api: (u32, u32),
    /// The game's build id, or `None`: `game.builds` not checked.
    pub game_build: Option<&'a str>,
    /// The API features this game has, or `None`: `requires` not checked.
    pub features: Option<&'a [&'a str]>,
}

/// Why an enabled mod does not load: the codes the vectors and the launcher use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OffReason {
    /// No mod with this id is there.
    NotInstalled,
    /// The pinned version is not there.
    VersionNotInstalled,
    /// Written for an API this Claysong does not run.
    Api,
    /// Needs another Claysong release.
    Claysong,
    /// Not for this game's build.
    GameBuild,
    /// Requires an API feature this game lacks.
    Feature,
    /// A required mod is not there.
    DependencyMissing,
    /// A required mod is there and off.
    DependencyDisabled,
    /// A required mod is on and does not load itself.
    DependencyFailed,
    /// A required or optional mod loads at a version it does not take.
    DependencyVersion,
    /// It names a loading mod incompatible.
    Incompatible,
    /// Another loading mod claims what it claims.
    Claim,
    /// Its dependencies order it after itself.
    Cycle,
}

impl OffReason {
    /// Its code, as the vectors and the launcher name it.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            OffReason::NotInstalled => "not-installed",
            OffReason::VersionNotInstalled => "version-not-installed",
            OffReason::Api => "api",
            OffReason::Claysong => "claysong",
            OffReason::GameBuild => "game-build",
            OffReason::Feature => "feature",
            OffReason::DependencyMissing => "dependency-missing",
            OffReason::DependencyDisabled => "dependency-disabled",
            OffReason::DependencyFailed => "dependency-failed",
            OffReason::DependencyVersion => "dependency-version",
            OffReason::Incompatible => "incompatible",
            OffReason::Claim => "claim",
            OffReason::Cycle => "cycle",
        }
    }

    /// What the Mods tab says of it.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            OffReason::NotInstalled => "it is not installed",
            OffReason::VersionNotInstalled => "the version profile.json pins is not installed",
            OffReason::Api => "it was written for an API version this Claysong does not run",
            OffReason::Claysong => "it needs another Claysong release",
            OffReason::GameBuild => "it is not for this game's build",
            OffReason::Feature => "it requires an API feature this game lacks",
            OffReason::DependencyMissing => "a mod it needs is not installed",
            OffReason::DependencyDisabled => "a mod it needs is off",
            OffReason::DependencyFailed => "a mod it needs does not load",
            OffReason::DependencyVersion => "a mod it names loads at a version it does not take",
            OffReason::Incompatible => "it is incompatible with a mod that loads",
            OffReason::Claim => "another mod that loads claims what it claims",
            OffReason::Cycle => "its dependencies order it after itself",
        }
    }
}

/// An enabled mod that does not load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Off {
    /// The list's id.
    pub id: String,
    /// Why.
    pub reason: OffReason,
    /// The mod, feature, build or claim the reason names.
    pub other: Option<String>,
}

/// What the resolver decided.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Resolution {
    /// The mods that load, in load order, as indexes into [`Input::installed`].
    pub order: Vec<usize>,
    /// The enabled mods that do not, in the list's order.
    pub off: Vec<Off>,
}

impl Resolution {
    /// Whether `id` loads.
    #[must_use]
    pub fn loads(&self, installed: &[&ModManifest], id: &str) -> bool {
        self.order.iter().any(|&i| installed[i].id == id)
    }

    /// Why `id` does not load, when it is enabled and does not.
    #[must_use]
    pub fn off_of(&self, id: &str) -> Option<&Off> {
        self.off.iter().find(|o| o.id == id)
    }
}

struct Cand<'a> {
    entry: ListEntry<'a>,
    m: Option<usize>,
    alive: bool,
    reason: Option<OffReason>,
    other: Option<String>,
}

struct R<'a, 'b> {
    input: &'b Input<'a>,
    c: Vec<Cand<'a>>,
    pending: Vec<Option<(OffReason, Option<String>)>>,
}

impl<'a> R<'a, '_> {
    fn man(&self, i: usize) -> &'a ModManifest {
        self.input.installed[self.c[i].m.expect("a live candidate has a manifest")]
    }

    fn alive_of(&self, id: &str) -> Option<usize> {
        (0..self.c.len()).find(|&i| self.c[i].alive && self.man(i).id == id)
    }

    fn cand_of(&self, id: &str) -> Option<usize> {
        (0..self.c.len()).find(|&i| self.c[i].entry.id == id)
    }

    fn installed(&self, id: &str) -> bool {
        self.input.installed.iter().any(|m| m.id == id)
    }

    fn off(&mut self, i: usize, reason: OffReason, other: Option<String>) {
        let c = &mut self.c[i];
        c.alive = false;
        c.reason = Some(reason);
        c.other = other;
    }

    /// Step 1: each enabled entry's manifest (a pinned version, or the newest installed).
    fn choose(&mut self) {
        for i in 0..self.c.len() {
            let entry = self.c[i].entry;
            let pin = match entry.version {
                Some(v) => match Version::parse(v, false) {
                    Some(p) => Some(p),
                    None => {
                        // (a pin that is no version pins nothing there)
                        self.off(i, OffReason::VersionNotInstalled, None);
                        continue;
                    }
                },
                None => None,
            };
            let mut chosen: Option<usize> = None;
            for (k, m) in self.input.installed.iter().enumerate() {
                if m.id != entry.id {
                    continue;
                }
                let take = match pin {
                    Some(p) => m.version == p && chosen.is_none(),
                    None => chosen.is_none_or(|c| m.version > self.input.installed[c].version),
                };
                if take {
                    chosen = Some(k);
                }
            }
            self.c[i].m = chosen;
            if chosen.is_some() {
                self.c[i].alive = true;
            } else {
                let reason = if entry.version.is_some() && self.installed(entry.id) {
                    OffReason::VersionNotInstalled
                } else {
                    OffReason::NotInstalled
                };
                self.off(i, reason, None);
            }
        }
    }

    /// Step 2: what a mod needs of this Claysong and this game, alone.
    fn own_checks(&mut self) {
        let input = self.input;
        for i in 0..self.c.len() {
            if !self.c[i].alive {
                continue;
            }
            let m = self.man(i);
            if let Some((major, minor)) = m.api {
                let (want_major, want_minor) = input.api;
                if major != want_major || (if want_major == 0 { minor != want_minor } else { minor > want_minor }) {
                    self.off(i, OffReason::Api, None);
                    continue;
                }
            }
            if m.dependencies.iter().any(|d| d.is_claysong() && !d.takes(input.claysong)) {
                self.off(i, OffReason::Claysong, Some("claysong".into()));
                continue;
            }
            if let Some(build) = input.game_build
                && !(m.builds.len() == 1 && m.builds[0] == "*")
                && !m.builds.iter().any(|b| b == build)
            {
                self.off(i, OffReason::GameBuild, Some(build.to_owned()));
                continue;
            }
            if let Some(features) = input.features
                && let Some(missing) = m.requires.iter().find(|q| !features.contains(&q.as_str()))
            {
                self.off(i, OffReason::Feature, Some(missing.clone()));
            }
        }
    }

    /// Every verdict of a round applied at once: whether any mod went off.
    fn apply(&mut self) -> bool {
        let mut any = false;
        for i in 0..self.c.len() {
            if let Some((reason, other)) = self.pending[i].take() {
                self.off(i, reason, other);
                any = true;
            }
        }
        any
    }

    /// Step 3: rounds, until a round takes no mod off: a required mod missing, off, failed or at a version it does not
    /// take; an optional mod that loads at a version it does not take.
    fn dependencies(&mut self) {
        loop {
            for i in 0..self.c.len() {
                if !self.c[i].alive {
                    continue;
                }
                for dep in &self.man(i).dependencies {
                    if self.pending[i].is_some() {
                        break;
                    }
                    if dep.kind == DepKind::Incompatible || dep.is_claysong() {
                        continue;
                    }
                    let t = self.alive_of(&dep.id);
                    let reason = if dep.kind.needs() {
                        match t {
                            None if !self.installed(&dep.id) => Some(OffReason::DependencyMissing),
                            None if self.cand_of(&dep.id).is_none() => Some(OffReason::DependencyDisabled),
                            None => Some(OffReason::DependencyFailed),
                            Some(t) if !dep.takes(self.man(t).version) => Some(OffReason::DependencyVersion),
                            Some(_) => None,
                        }
                    } else {
                        t.filter(|&t| !dep.takes(self.man(t).version)).map(|_| OffReason::DependencyVersion)
                    };
                    if let Some(r) = reason {
                        self.pending[i] = Some((r, Some(dep.id.clone())));
                    }
                }
            }
            if !self.apply() {
                break;
            }
        }
    }

    /// Step 4: conflicts among the mods still loading, all at once: a mod that names a loading mod incompatible, and
    /// every mod that claims what another loading mod claims.
    fn conflicts(&mut self) {
        for i in 0..self.c.len() {
            if !self.c[i].alive {
                continue;
            }
            let m = self.man(i);
            for dep in &m.dependencies {
                if dep.kind == DepKind::Incompatible
                    && let Some(t) = self.alive_of(&dep.id)
                {
                    self.pending[i] = Some((OffReason::Incompatible, Some(self.man(t).id.clone())));
                    break;
                }
            }
            'claims: for claim in &m.claims {
                if self.pending[i].is_some() {
                    break;
                }
                for j in 0..self.c.len() {
                    if j != i && self.c[j].alive && self.man(j).claims.contains(claim) {
                        self.pending[i] = Some((OffReason::Claim, Some(self.man(j).id.clone())));
                        break 'claims;
                    }
                }
            }
        }
        self.apply();
    }

    /// The candidates `i`'s ordering edges reach: its dependencies that load first (required, optional, hidden; not
    /// `~`, not `!`).
    fn edges(&self, i: usize) -> Vec<usize> {
        self.man(i)
            .dependencies
            .iter()
            .filter(|d| !matches!(d.kind, DepKind::Incompatible | DepKind::Unordered) && !d.is_claysong())
            .filter_map(|d| self.alive_of(&d.id))
            .collect()
    }

    /// Tarjan's strongly connected components over the ordering edges (without recursion: a chain of thousands of
    /// mods is no stack's depth): the members of every component of two or more mods are marked (pending, cycle,
    /// naming a member they depend on).
    fn mark_cycles(&mut self) {
        let n = self.c.len();
        let mut index = vec![0usize; n]; // (0: not visited)
        let mut low = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut comp = vec![usize::MAX; n];
        let mut stack = Vec::new();
        let mut counter = 0;
        let edges: Vec<Vec<usize>> = (0..n).map(|i| if self.c[i].alive { self.edges(i) } else { Vec::new() }).collect();
        for root in 0..n {
            if !self.c[root].alive || index[root] != 0 {
                continue;
            }
            // (each frame: a node and how many of its edges are done)
            let mut work = vec![(root, 0usize)];
            counter += 1;
            index[root] = counter;
            low[root] = counter;
            stack.push(root);
            on_stack[root] = true;
            while let Some(top) = work.last_mut() {
                let v = top.0;
                if let Some(&w) = edges[v].get(top.1) {
                    top.1 += 1;
                    if index[w] == 0 {
                        counter += 1;
                        index[w] = counter;
                        low[w] = counter;
                        stack.push(w);
                        on_stack[w] = true;
                        work.push((w, 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(index[w]);
                    }
                    continue;
                }
                work.pop();
                if low[v] == index[v] {
                    let mut members = Vec::new();
                    loop {
                        let w = stack.pop().expect("the component's root is on the stack");
                        on_stack[w] = false;
                        comp[w] = v;
                        members.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if members.len() >= 2 {
                        for &m in &members {
                            if let Some(&t) = edges[m].iter().find(|&&t| comp[t] == v) {
                                self.pending[m] = Some((OffReason::Cycle, Some(self.man(t).id.clone())));
                            }
                        }
                    }
                }
                // (a finished component is not the parent's: only a node still on the stack lowers it)
                if let Some(&(parent, _)) = work.last()
                    && on_stack[v]
                {
                    low[parent] = low[parent].min(low[v]);
                }
            }
        }
    }

    /// Step 5: cycles off, then step 3 again; until there is no cycle.
    fn cycles(&mut self) {
        loop {
            self.mark_cycles();
            if !self.apply() {
                return;
            }
            self.dependencies();
        }
    }

    /// Step 6: the order: a mod whose ordering dependencies have all been placed, the first in the list first.
    fn order(&self) -> Vec<usize> {
        let n = self.c.len();
        let edges: Vec<Vec<usize>> = (0..n).map(|i| if self.c[i].alive { self.edges(i) } else { Vec::new() }).collect();
        let mut placed = vec![false; n];
        let mut out = Vec::new();
        while let Some(pick) = (0..n).find(|&i| self.c[i].alive && !placed[i] && edges[i].iter().all(|&t| placed[t])) {
            placed[pick] = true;
            out.push(self.c[pick].m.expect("a live candidate has a manifest"));
        }
        out
    }
}

/// Which of the list's enabled mods load, and in which order.
#[must_use]
pub fn resolve(input: &Input<'_>) -> Resolution {
    // (the enabled entries; an id's first entry is the mod's, a later one ignored, as profile.json's reader does)
    let mut c: Vec<Cand<'_>> = Vec::new();
    for (i, e) in input.list.iter().enumerate() {
        if !e.enabled || input.list[..i].iter().any(|p| p.id == e.id) {
            continue;
        }
        c.push(Cand { entry: *e, m: None, alive: false, reason: None, other: None });
    }
    let n = c.len();
    let mut r = R { input, c, pending: vec![None; n] };
    r.choose();
    r.own_checks();
    r.dependencies();
    r.conflicts();
    r.dependencies();
    r.cycles();
    let order = r.order();
    let off =
        r.c.iter()
            .filter(|c| !c.alive)
            .map(|c| Off {
                id: c.entry.id.to_owned(),
                reason: c.reason.expect("an off candidate has its reason"),
                other: c.other.clone(),
            })
            .collect();
    Resolution { order, off }
}

/// Where one of a mod's dependencies stands after a resolve ([`needs`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeedState {
    /// It loads, at a version the dependency takes.
    Loads,
    /// It loads, at a version the dependency does not take.
    WrongVersion,
    /// No copy of it is there.
    Missing,
    /// It is there and off.
    Off,
    /// It is on and does not load itself.
    WontLoad,
}

impl NeedState {
    /// Its code, as the tools name it.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            NeedState::Loads => "loads",
            NeedState::WrongVersion => "wrong-version",
            NeedState::Missing => "missing",
            NeedState::Off => "off",
            NeedState::WontLoad => "wont-load",
        }
    }
}

/// One dependency of a mod and where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    /// The dependency, as the mod's manifest gives it.
    pub dep: crate::manifest::Dep,
    /// Where it stands.
    pub state: NeedState,
    /// The version that loads, else the newest there (`None`: none is there).
    pub have: Option<Version>,
}

/// Each dependency of `m` on another mod (not `claysong`, not an incompatible one), in its manifest's order, and where
/// it stands after the resolve `r` of `installed`: it loads (at a version it takes, or not), no copy of it is there, it
/// is off (`on` says which mods are switched on), or it is on and does not load itself.
#[must_use]
pub fn needs(installed: &[&ModManifest], r: &Resolution, m: &ModManifest, on: impl Fn(&str) -> bool) -> Vec<Need> {
    let mut out = Vec::new();
    for d in &m.dependencies {
        if d.is_claysong() || d.kind == DepKind::Incompatible {
            continue;
        }
        if let Some(&k) = r.order.iter().find(|&&k| installed[k].id == d.id) {
            let v = installed[k].version;
            let state = if d.takes(v) { NeedState::Loads } else { NeedState::WrongVersion };
            out.push(Need { dep: d.clone(), state, have: Some(v) });
            continue;
        }
        let newest = installed.iter().filter(|x| x.id == d.id).map(|x| x.version).max();
        let state = match newest {
            None => NeedState::Missing,
            Some(_) if !on(&d.id) => NeedState::Off,
            Some(_) => NeedState::WontLoad,
        };
        out.push(Need { dep: d.clone(), state, have: newest });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Reader, parse};
    use serde_json::Value as J;

    /// Every case of `game/crates/api/vectors/resolve.json`, the launcher's too.
    #[test]
    fn the_shared_vectors() {
        let text = include_str!("../../vectors/resolve.json");
        let v: J = serde_json::from_str(text).unwrap();
        let mut failures = Vec::new();
        for case in v["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let read = |m: &J, reader| parse(serde_json::to_string(m).unwrap().as_bytes(), reader).unwrap();
            let mut mans: Vec<ModManifest> =
                case["installed"].as_array().unwrap().iter().map(|m| read(m, Reader::Player)).collect();
            for s in case.get("system").and_then(J::as_array).into_iter().flatten() {
                mans.push(read(s, Reader::System));
            }
            let installed: Vec<&ModManifest> = mans.iter().collect();
            let list: Vec<ListEntry<'_>> = case["list"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| ListEntry {
                    id: e["id"].as_str().unwrap(),
                    enabled: e.get("enabled").and_then(J::as_bool).unwrap_or(true),
                    version: e.get("version").and_then(J::as_str),
                })
                .collect();
            let api = case["api"].as_str().unwrap().split_once('.').unwrap();
            let features: Option<Vec<&str>> =
                case["features"].as_array().map(|a| a.iter().map(|f| f.as_str().unwrap()).collect());
            let input = Input {
                installed: &installed,
                list: &list,
                claysong: Version::parse(case["claysong"].as_str().unwrap(), false).unwrap(),
                api: (api.0.parse().unwrap(), api.1.parse().unwrap()),
                game_build: case["game_build"].as_str(),
                features: features.as_deref(),
            };
            let got = resolve(&input);
            let order: Vec<String> =
                got.order.iter().map(|&i| format!("{}@{}", installed[i].id, installed[i].version)).collect();
            let want_order: Vec<&str> = case["order"].as_array().unwrap().iter().map(|o| o.as_str().unwrap()).collect();
            if order != want_order {
                failures.push(format!("{name}: order {order:?}, not {want_order:?}"));
            }
            let off: Vec<(String, &str, Option<String>)> =
                got.off.iter().map(|o| (o.id.clone(), o.reason.code(), o.other.clone())).collect();
            let want_off: Vec<(String, &str, Option<String>)> = case["off"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    (
                        o["id"].as_str().unwrap().to_owned(),
                        o["reason"].as_str().unwrap(),
                        o["other"].as_str().map(str::to_owned),
                    )
                })
                .collect();
            if off != want_off {
                failures.push(format!("{name}: off {off:?}, not {want_off:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_long_chain_needs_no_deep_stack() {
        let mans: Vec<ModManifest> = (0..5000)
            .map(|i| {
                let dep = if i > 0 { format!(",\"dependencies\":[\"c/m{}\"]", i - 1) } else { String::new() };
                let t = format!("{{\"id\":\"c/m{i}\",\"name\":\"m\",\"version\":\"1.0.0\"{dep}}}");
                parse(t.as_bytes(), Reader::Player).unwrap()
            })
            .collect();
        let installed: Vec<&ModManifest> = mans.iter().collect();
        let ids: Vec<String> = (0..5000).rev().map(|i| format!("c/m{i}")).collect();
        let list: Vec<ListEntry<'_>> = ids.iter().map(|id| ListEntry { id, enabled: true, version: None }).collect();
        let input = Input {
            installed: &installed,
            list: &list,
            claysong: Version::new(0, 9, 0),
            api: (0, 3),
            game_build: None,
            features: None,
        };
        let r = resolve(&input);
        assert_eq!(r.order.len(), 5000);
        assert_eq!(installed[r.order[0]].id, "c/m0");
    }

    #[test]
    fn where_each_dependency_stands() {
        let read = |t: &str| parse(t.as_bytes(), Reader::Player).unwrap();
        let mans = [
            read(
                r#"{"id":"c/a","name":"a","version":"1.0.0","dependencies":
                ["c/b >= 2.0.0","c/l","? c/off","c/gone","c/fails","! c/x","claysong >= 0.1.0"]}"#,
            ),
            read(r#"{"id":"c/b","name":"b","version":"1.5.0"}"#),
            read(r#"{"id":"c/l","name":"l","version":"1.0.0"}"#),
            read(r#"{"id":"c/off","name":"o","version":"3.0.0"}"#),
            read(r#"{"id":"c/fails","name":"f","version":"1.0.0","dependencies":["c/gone"]}"#),
        ];
        let installed: Vec<&ModManifest> = mans.iter().collect();
        let list: Vec<ListEntry<'_>> =
            ["c/a", "c/b", "c/l", "c/fails"].iter().map(|id| ListEntry { id, enabled: true, version: None }).collect();
        let input = Input {
            installed: &installed,
            list: &list,
            claysong: Version::new(1, 0, 0),
            api: (0, 1),
            game_build: None,
            features: None,
        };
        let r = resolve(&input);
        let got: Vec<(String, &str, Option<String>)> =
            needs(&installed, &r, &mans[0], |id| list.iter().any(|e| e.id == id))
                .into_iter()
                .map(|n| (n.dep.id, n.state.code(), n.have.map(|v| v.to_string())))
                .collect();
        let want = [
            ("c/b", "wrong-version", Some("1.5.0")),
            ("c/l", "loads", Some("1.0.0")),
            ("c/off", "off", Some("3.0.0")),
            ("c/gone", "missing", None),
            ("c/fails", "wont-load", Some("1.0.0")),
        ];
        let want: Vec<(String, &str, Option<String>)> =
            want.iter().map(|(i, s, h)| ((*i).to_owned(), *s, h.map(str::to_owned))).collect();
        assert_eq!(got, want);
    }
}
