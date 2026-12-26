//! The Mods tab's Get mods page (docs/dev/reference/mod-ops.md): the mods the profile's sources offer, installed,
//! updated and removed over the builder's channel ([`crate::builder_connection`]). The game never fetches anything: the
//! builder searches its sources, installs by id, source, version and sha256 from what it listed, and says
//! `profile_changed`; the page then asks again and offers Restart to apply (a build first when a code mod changed:
//! `restart` with `build`). A mod's code warning accepted with a channel is the builder's `request_trust` (its window asks
//! the player); a switch or a move of the list is `set_mods` ([`set_mods`], the loader's writer of the profile).
//!
//! Without a channel the page is read only: it says why, and nothing on it installs.
//!
//! This is the page's model alone, with no drawing: its view is the Mods tab's, on the mods' UI (#2434's settings
//! stage 2 moves the tab there), which reads [`with`]'s [`Page`] and calls its actions ([`Page::refresh`],
//! [`Page::install`], [`Page::remove`], [`Page::trust`]). Until then the tab's code warning goes through
//! [`Page::trust`] and its switches through [`set_mods`].

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use crate::builder_connection::{self, Answer, Connection, Refusal, Release};

/// One mod a source offers, as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// What it is, one line.
    pub summary: String,
    /// The source offering it, as the builder names it.
    pub source: String,
    /// It comes from a repo (`false`: a single mod's source, "not from a repo").
    pub from_repo: bool,
    /// Its newest release: version and content hash (`None`: none for this Claysong).
    pub latest: Option<(String, String)>,
    /// The version the profile has (`"manual"`: a mod of its own folder), `None` not installed.
    pub installed: Option<String>,
    /// Its icon: a file the builder fetched into its cache (`""` none). Drawn as an opaque image, never fetched.
    pub icon: String,
}

impl Item {
    fn of(m: &Value) -> Option<Item> {
        let s = |k: &str| m.get(k).and_then(Value::as_str).map(|s| s.chars().take(300).collect::<String>());
        let latest = m.get("latest").filter(|l| l.is_object()).and_then(|l| {
            let v = |k: &str| l.get(k).and_then(Value::as_str).map(str::to_owned);
            v("version").zip(v("sha256"))
        });
        Some(Item {
            id: s("id")?,
            name: s("name").unwrap_or_default(),
            summary: s("summary").unwrap_or_default(),
            source: s("source")?,
            from_repo: m.get("from_repo").and_then(Value::as_bool).unwrap_or(false),
            latest,
            installed: s("installed"),
            icon: s("icon").unwrap_or_default(),
        })
    }

    /// Whether its newest release is not the one installed (a source's mod installed at another version).
    #[must_use]
    pub fn update(&self) -> bool {
        matches!((&self.installed, &self.latest), (Some(have), Some((v, _))) if have != "manual" && have != v)
    }

    /// Its newest release, to install.
    fn release(&self) -> Option<Release> {
        self.latest.as_ref().map(|(version, sha256)| Release {
            id: self.id.clone(),
            source: self.source.clone(),
            version: version.clone(),
            sha256: sha256.clone(),
        })
    }
}

/// What the page offers after a change: nothing, a restart, or a restart with a build first (a code mod changed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Restart {
    /// Nothing changed.
    #[default]
    None,
    /// The mods changed: they load at the next start.
    Plain,
    /// A code mod changed: the builder builds the game first (`restart`, `args.build`).
    Build,
}

impl Restart {
    fn at_least(self, o: Restart) -> Restart {
        match (self, o) {
            (Restart::Build, _) | (_, Restart::Build) => Restart::Build,
            (Restart::Plain, _) | (_, Restart::Plain) => Restart::Plain,
            _ => Restart::None,
        }
    }
}

/// What a request was sent for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    Search,
    Install(String),
    Remove(String),
    Trust(String),
    SetMods,
}

/// The page.
#[derive(Debug, Default)]
pub struct Page {
    /// The mods listed, by name.
    pub items: Vec<Item>,
    /// What the page says now: the last change, or why it was refused (`""` nothing).
    pub status: String,
    /// The last status is a refusal or a failure.
    pub failed: bool,
    /// What the page offers.
    pub restart: Restart,
    /// One more each time something on it changed (the menu's snapshot is built again).
    pub serial: u64,
    /// It was asked for at least once.
    pub searched: bool,
    asked: HashMap<u64, Purpose>,
}

impl Page {
    /// Whether a request of the page waits for its answer, and what it is doing (the builder's progress).
    #[must_use]
    pub fn busy(&self, connection: Option<&Connection>) -> Option<(String, f64)> {
        let (&id, p) = self.asked.iter().find(|(_, p)| **p != Purpose::SetMods)?;
        let what = match p {
            Purpose::Search => "Looking at the sources".to_owned(),
            Purpose::Install(id) => format!("Installing {id}"),
            Purpose::Remove(id) => format!("Removing {id}"),
            Purpose::Trust(id) => format!("Waiting for your answer in Claysong's window about {id}"),
            Purpose::SetMods => String::new(),
        };
        Some(connection.and_then(|l| l.progress(id)).map_or((what.clone(), 0.0), |(t, f)| (format!("{what}: {t}"), f)))
    }

    fn said(&mut self, text: impl Into<String>, failed: bool) {
        self.status = text.into();
        self.failed = failed;
        self.serial += 1;
    }

    fn send(&mut self, connection: Option<&Connection>, op: &str, args: Value, purpose: Purpose) {
        let sent = match connection {
            None if op == "search" => Err(Refusal::new_read_only_search()),
            None => Err(Refusal::read_only()),
            Some(l) => l.request(op, args),
        };
        match sent {
            Ok(id) => {
                self.asked.insert(id, purpose);
                self.serial += 1;
            }
            Err(r) => {
                host_sys::log::info(&format!("mods: {op} not sent: {r}"));
                self.said(r.text, true);
            }
        }
    }

    /// Asks for the list again: every mod the sources offer, by name.
    pub fn refresh(&mut self, connection: Option<&Connection>) {
        self.searched = true;
        if self.asked.values().any(|p| *p == Purpose::Search) {
            return;
        }
        self.send(connection, "search", json!({"sort": "name", "per_page": 100}), Purpose::Search);
    }

    /// Installs the `index`th mod listed, or updates it to its newest release.
    pub fn install(&mut self, connection: Option<&Connection>, index: usize) {
        let Some(item) = self.items.get(index).cloned() else { return };
        let Some(release) = item.release() else {
            self.said(format!("{} has no release for this Claysong", item.name), true);
            return;
        };
        let op = if item.update() { "update" } else { "install" };
        if item.installed.is_some() && op == "install" {
            self.said(format!("{} is installed", item.name), false);
            return;
        }
        self.send(connection, op, release.args(), Purpose::Install(item.id));
    }

    /// Removes mod `id` from the profile (its version stays in the builder's store for a while).
    pub fn remove(&mut self, connection: Option<&Connection>, id: &str) {
        self.send(connection, "remove", json!({"id": id}), Purpose::Remove(id.to_owned()));
    }

    /// Asks the builder to ask the player to trust mod `id`'s code (its window, never the game's).
    pub fn trust(&mut self, connection: Option<&Connection>, id: &str) {
        self.grant(connection, id, &[]);
    }

    /// Asks the builder to ask the player to trust mod `id` and grant it `permissions` (the Mods tab's permission
    /// page): the builder checks each is one the mod declares, and writes them only on Accept.
    pub fn grant(&mut self, connection: Option<&Connection>, id: &str, permissions: &[String]) {
        let args =
            if permissions.is_empty() { json!({"id": id}) } else { json!({"id": id, "permissions": permissions}) };
        self.send(connection, "request_trust", args, Purpose::Trust(id.to_owned()));
    }

    /// The answers and events that came: the list, what changed, what was refused. `true` when the builder said
    /// `profile_changed` (the loader reads the profile again).
    pub fn pump(&mut self, connection: &Connection) -> bool {
        for a in connection.take_answers() {
            self.answer(connection, a);
        }
        if let Some(code) = connection.take_profile_changed() {
            self.restart = self.restart.at_least(if code { Restart::Build } else { Restart::Plain });
            self.serial += 1;
            if self.searched {
                self.refresh(Some(connection));
            }
            return true;
        }
        false
    }

    fn answer(&mut self, connection: &Connection, a: Answer) {
        let Some(purpose) = self.asked.remove(&a.id) else { return };
        self.serial += 1;
        let r = match a.result {
            Ok(r) => r,
            Err(e) => {
                host_sys::log::info(&format!("mods: the builder refused {}: {e}", a.op));
                self.said(e.text, true);
                return;
            }
        };
        let code = r.get("code").and_then(Value::as_bool).unwrap_or(false);
        match purpose {
            Purpose::Search => {
                self.items =
                    r.get("mods").and_then(Value::as_array).into_iter().flatten().filter_map(Item::of).collect();
            }
            Purpose::Install(id) => {
                let v = r.get("version").or_else(|| r.get("to")).and_then(Value::as_str).unwrap_or_default();
                self.restart = self.restart.at_least(if code { Restart::Build } else { Restart::Plain });
                self.said(format!("{id} {v} installed: it loads at the next start"), false);
                self.refresh(Some(connection));
            }
            Purpose::Remove(id) => {
                self.restart = self.restart.at_least(Restart::Build);
                self.said(format!("{id} removed: it is gone at the next start"), false);
                self.refresh(Some(connection));
            }
            Purpose::Trust(id) => {
                if r.get("accepted").and_then(Value::as_bool) == Some(true) {
                    self.restart = self.restart.at_least(Restart::Build);
                    self.said(format!("{id}'s code is trusted: it runs from the next start"), false);
                } else {
                    self.said(format!("{id}'s code was not trusted"), false);
                }
            }
            Purpose::SetMods => {}
        }
    }
}

impl Refusal {
    /// The page's refusal to list mods without a channel.
    fn new_read_only_search() -> Refusal {
        let mut r = Refusal::read_only();
        r.text = "Getting mods needs Claysong: start the game from Claysong to browse and install mods".into();
        r
    }
}

static PAGE: Mutex<Option<Page>> = Mutex::new(None);

/// `f` with the page (made at its first use).
pub fn with<R>(f: impl FnOnce(&mut Page) -> R) -> R {
    let mut p = PAGE.lock().unwrap_or_else(PoisonError::into_inner);
    f(p.get_or_insert_with(Page::default))
}

/// The page brought up to date with the channel's answers (the Mods tab's snapshot calls it, on the menu's thread);
/// a `profile_changed` has the loader read the profile again.
pub fn pump() {
    if let Some(l) = builder_connection::connection()
        && with(|p| p.pump(l))
    {
        crate::mods_host::profile_changed();
    }
}

/// The loader's writer of the profile's list when the game has a channel: the switches and the order sent as
/// `set_mods` (the builder writes `profile.json` under its edit lock). `false` without a channel (the loader writes
/// the file itself).
pub fn set_mods(mods: &[(String, bool, Option<String>)]) -> bool {
    let Some(l) = builder_connection::connection() else { return false };
    let list: Vec<Value> = mods
        .iter()
        .map(|(id, on, granted)| {
            let mut e = json!({"id": id, "on": on});
            // (the player's yes to its permissions, kept by the builder: the confined game cannot write the profile;
            // the unsafe tier's are the trust file's and never sent)
            if let Some(g) = granted.as_deref().and_then(|g| serde_json::from_str::<Vec<String>>(g).ok()) {
                let g: Vec<String> = g.into_iter().filter(|n| !api::loader::trust::is_unsafe(n)).collect();
                e["granted"] = json!(g);
            }
            e
        })
        .collect();
    with(|p| p.send(Some(l), "set_mods", json!({"mods": list}), Purpose::SetMods));
    true
}

impl Page {
    /// Whether a `set_mods` the page sent waits for the builder's answer.
    #[must_use]
    pub fn set_mods_pending(&self) -> bool {
        self.asked.values().any(|p| *p == Purpose::SetMods)
    }

    /// The page pumped until every `set_mods` it sent is answered (the builder wrote the profile), at most `timeout`:
    /// whether none waits now.
    pub fn settle_set_mods(&mut self, connection: &Connection, timeout: std::time::Duration) -> bool {
        let until = std::time::Instant::now() + timeout;
        loop {
            self.pump(connection);
            if !self.set_mods_pending() {
                return true;
            }
            if std::time::Instant::now() >= until || connection.closed() {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// How long a restart waits for the builder to answer the Mods tab's last `set_mods`.
pub const SET_MODS_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Every `set_mods` sent is answered (the builder wrote the switches into the profile) before the game asks it for
/// `restart`: a restart asked first would end the game before the switch reached the profile, and the game
/// would come back with the mod as it was. Whether none waits now.
pub fn set_mods_settled(connection: &Connection) -> bool {
    with(|p| p.settle_set_mods(connection, SET_MODS_WAIT))
}

/// Whether the page offers a restart with a build (a code mod installed, removed or trusted).
#[must_use]
pub fn wants_build() -> bool {
    with(|p| p.restart == Restart::Build)
}

#[cfg(test)]
mod tests;
