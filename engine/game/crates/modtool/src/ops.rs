//! The mod operations, defined once: what the game asks the builder over its channel (`modhook::serve`) and what the
//! CLI's commands do (`Longshot.exe mod <command> --output json` answers with the same result types).
//!
//! The builder's channel (#2286) carries JSON lines: the game sends `{"id": N, "op": "...", "args": {...}}`, the
//! builder answers `{"id": N, "ok": true, "result": ...}` or `{"id": N, "ok": false, "code": "...", "text": "..."}`
//! and sends events `{"event": "...", ...}`. The builder answers `hello`, `profile`, `restart` and `cancel`
//! itself; the ops here are the rest ([`Op`]). The game is untrusted on the channel ([`Caller::Game`]):
//!
//! - it installs, updates and removes only from the configured sources, by id, version and content hash: it never
//!   adds a source or names a URL;
//! - it asks for trust ([`Op::RequestTrust`]), the builder's own window asks the player, and the answer is the
//!   player's: the game never decides, and [`Op::SetMods`] never changes a mod's `granted` list or the trust file;
//! - every write is made under the profile's edit lock.

use serde::{Deserialize, Serialize};

/// Who asks: the player (at a terminal, or through the launcher) or the game over its channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The player's own: `Longshot.exe mod ...`, and the launcher over `mod serve`. May add and remove sources and
    /// name a URL.
    Cli,
    /// The game over the builder's channel: only what the module doc allows.
    Game,
}

/// One operation and its arguments (`{"op": "...", "args": {...}}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// The profile's mods: which are on, and their order. Every other key of each entry is kept as it is; `granted`
    /// and trust are never changed here.
    SetMods(SetMods),
    /// The configured sources and what each holds (`refresh`: fetched again first).
    Sources(SourcesArgs),
    /// A source added (not from the game): what it is, found first; added only with `yes`.
    SourceAdd(SourceAdd),
    /// A source removed (not from the game).
    SourceRemove(SourceUrl),
    /// The sources in a new order, every one named once (not from the game).
    SourceOrder(SourceOrder),
    /// The mods the sources offer, matching a query.
    Search(SearchArgs),
    /// The tags and categories the sources' mods have, each with how many mods.
    Tags(TagsArgs),
    /// One source fetched again (`url`), or every one (none).
    SourceRefresh(RefreshArgs),
    /// One mod's details: its manifest, readme, media, releases, licences and vendored packages.
    Details(DetailsArgs),
    /// The profile's mods, each with the newest release its source has.
    Installed(InstalledArgs),
    /// The profile's source mods whose source has a newer release.
    CheckUpdates(SourcesArgs),
    /// A mod from a source into the store and the profile.
    Install(Pick),
    /// A mod already installed to another release of its source.
    Update(Pick),
    /// A source mod pinned at a version (installed at it first when the profile has another): updates leave it there
    /// (not from the game).
    Pin(PinArgs),
    /// A mod's pin taken off: updates move it again (not from the game).
    Unpin(IdArgs),
    /// A mod moved in the profile's load order (not from the game: its Mods tab moves them).
    Order(OrderArgs),
    /// A mod of the profile switched on (not from the game: its Mods tab has its own switch).
    Enable(IdArgs),
    /// A mod of the profile switched off (not from the game).
    Disable(IdArgs),
    /// A mod out of the profile (the store keeps its files while another profile uses them).
    Remove(RemoveArgs),
    /// Ask the player, in the builder's own window, to trust a mod's code (its content hash and permissions).
    RequestTrust(TrustArgs),
    /// The load order of a set of mods and what keeps any of them from loading, by the game loader's own rules.
    Resolve(ResolveArgs),
    /// A local `.lsmod` or mod folder copied into the profile's own `mods/` (not from the game).
    AddFile(PathArgs),
    /// A folder in the emulators' layout (`<name>/romfs`, `exefs`, `cheats`) copied into the profile's own `mods/`,
    /// each as `local/<name>` (not from the game).
    Import(PathArgs),
    /// The store's versions no profile pins, removed (not from the game).
    StoreGc(GcArgs),
}

/// The ops the builder's channel hands this crate (`build_driver::modhook::serve`; what `hello` lists beside the
/// builder's own): every [`Op`] but `set_mods`, which the builder answers itself.
pub const HOOK_OPS: &[&str] = &[
    "sources",
    "source_add",
    "source_remove",
    "source_order",
    "search",
    "tags",
    "details",
    "installed",
    "check_updates",
    "install",
    "update",
    "remove",
    "request_trust",
    "resolve",
    "add_file",
    "import",
    "store_gc",
];

/// `set_mods`' arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMods {
    /// The profile's mods in their new order, each `{id, on}` (other keys are refused: they are not the game's to
    /// set).
    pub mods: Vec<ModOn>,
}

/// One mod's place and switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModOn {
    /// The mod's id.
    pub id: String,
    /// Whether it loads.
    pub on: bool,
}

/// `sources`' arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcesArgs {
    /// Fetch each source again first.
    #[serde(default)]
    pub refresh: bool,
}

/// `source_add`'s arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceAdd {
    /// The source's URL: a git repository, a `claysong-repo.json` or an `.lsmod` (HTTPS).
    pub url: String,
    /// A single mod's folder inside a git repository (or `?path=` in the URL).
    #[serde(default)]
    pub path: Option<String>,
    /// The repo's key (base64) the player accepts: needed when it changed since the repo was added.
    #[serde(default)]
    pub accept_key: Option<String>,
    /// A single git mod: its default branch's newest commit offered too, as a pre-release.
    #[serde(default)]
    pub follow_branch: bool,
    /// Add it (without: only say what it is).
    #[serde(default)]
    pub yes: bool,
}

/// A source named by its URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceUrl {
    /// The source's URL, as `sources` lists it.
    pub url: String,
}

/// `source_order`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceOrder {
    /// Every source's URL once, in the new order.
    pub urls: Vec<String>,
}

/// How `search` orders what it finds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// The best match first (then by name).
    #[default]
    Relevance,
    /// By name.
    Name,
    /// The most recently changed first.
    Updated,
}

/// `search`'s arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    /// Words the mod's id, name or summary holds (empty: every mod).
    #[serde(default)]
    pub text: String,
    /// Tags it has, all of them.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The order.
    #[serde(default)]
    pub sort: Sort,
    /// The page, from 0.
    #[serde(default)]
    pub page: u32,
    /// Mods a page (at most 100; 0: 50).
    #[serde(default)]
    pub per_page: u32,
    /// Only this source (its URL, as `sources` lists it).
    #[serde(default)]
    pub source: Option<String>,
    /// Mods of the unsafe tier too (left out by default).
    #[serde(default, rename = "unsafe")]
    pub include_unsafe: bool,
    /// Only mods whose newest release fits this game's API.
    #[serde(default)]
    pub fits: bool,
}

/// `details`' arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailsArgs {
    /// The mod's id.
    pub id: String,
    /// The source (the first by the player's order that has it when left out).
    #[serde(default)]
    pub source: Option<String>,
}

/// `installed`'s arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledArgs {
    /// Another profile's folder (not from the game: the game's is its own).
    #[serde(default)]
    pub profile: Option<String>,
}

/// A local path: `add_file`'s and `import`'s argument.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathArgs {
    /// The file or folder.
    pub path: String,
    /// Only say what it would add (id, version, whether it replaces a mod of the profile, code, permissions).
    #[serde(default)]
    pub plan: bool,
    /// Replace a mod of the same id the profile has (refused without it).
    #[serde(default)]
    pub replace: bool,
    /// `import`: the name the mod is shown by (its id is made from it), for a path that holds one mod.
    #[serde(default)]
    pub name: Option<String>,
}

/// `store_gc`'s arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GcArgs {
    /// Only say what it would remove and free.
    #[serde(default)]
    pub dry_run: bool,
}

/// A release picked from a configured source: what `install` and `update` take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    /// The mod's id.
    pub id: String,
    /// The source, as `sources` lists it (the CLI may leave it out: the first source by the player's order that has
    /// the mod).
    #[serde(default)]
    pub source: Option<String>,
    /// The release's version (the CLI may leave it out: the newest).
    #[serde(default)]
    pub version: Option<String>,
    /// The release's content hash, as the source lists it (required from the game).
    #[serde(default)]
    pub sha256: Option<String>,
    /// Only the plan: every mod an install would fetch (the release and the dependencies it needs), nothing done.
    #[serde(default)]
    pub plan: bool,
}

/// `tags`' arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagsArgs {
    /// Only this source's mods.
    #[serde(default)]
    pub source: Option<String>,
}

/// `source_refresh`'s arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshArgs {
    /// The source, as `sources` lists it (none: every source).
    #[serde(default)]
    pub url: Option<String>,
}

/// `pin`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinArgs {
    /// The mod's id.
    pub id: String,
    /// The version to keep it at (its source's release).
    pub version: String,
}

/// `order`'s arguments: one of `up`, `down`, `to`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderArgs {
    /// The mod's id.
    pub id: String,
    /// One place earlier.
    #[serde(default)]
    pub up: bool,
    /// One place later.
    #[serde(default)]
    pub down: bool,
    /// To this place, from 1 (past the end: last).
    #[serde(default)]
    pub to: Option<usize>,
}

/// A mod named by its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdArgs {
    /// The mod's id.
    pub id: String,
}

/// `remove`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveArgs {
    /// The mod's id.
    pub id: String,
    /// Out of every profile of this PC (not from the game).
    #[serde(default)]
    pub all_profiles: bool,
    /// A mod of the profile's own folder keeps its files in mods/ (by default they are deleted with it).
    #[serde(default)]
    pub keep_files: bool,
}

/// `request_trust`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustArgs {
    /// The mod's id (installed in the profile).
    pub id: String,
    /// Permissions to grant on Accept (the Mods tab's permission page): each one the mod's `mod.toml` declares
    /// (`permissions` or `optionalPermissions`), at most [`TRUST_PERMISSIONS_MAX`]. Empty: its code and the unsafe
    /// tier it requires, as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
    /// The asker has shown the player its own prompt and the player accepted (a launcher's `mod allow --yes`): no
    /// window. Never from the game; needs `sha256`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirmed: bool,
    /// The content hash the player was shown (`details`' or `installed`'s): refused when the files are not it now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The most permissions one `request_trust` names: every permission the schema has.
pub const TRUST_PERMISSIONS_MAX: usize = api::bindings::Permission::ALL.len();

/// `resolve`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveArgs {
    /// The mods to load, in the list's order, each on.
    pub mods: Vec<ResolveMod>,
}

/// One mod of a set to resolve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveMod {
    /// The mod's id.
    pub id: String,
    /// A pinned version (none: the newest there).
    #[serde(default)]
    pub version: Option<String>,
}

/// What an operation failed with: `{"ok": false, "code": ..., "text": ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{text}")]
pub struct OpError {
    /// A short code a program reads (`refused`, `not_found`, `hash_mismatch`, `cancelled`, `failed`...).
    pub code: String,
    /// What a person reads.
    pub text: String,
}

impl OpError {
    /// An error with `code`.
    pub fn new(code: &str, text: impl Into<String>) -> Self {
        Self { code: code.into(), text: text.into() }
    }

    /// A request the caller may not make (the game naming a URL, a source not configured...).
    pub fn refused(text: impl Into<String>) -> Self {
        Self::new("refused", text)
    }
}

/// An event an operation sends while it runs, with its request's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// How far it is (`done` of `total` bytes or steps, `total` 0 when not known).
    Progress {
        /// The request's id.
        id: u64,
        /// What it is doing.
        text: String,
        /// Done so far.
        done: u64,
        /// Of.
        total: u64,
    },
    /// It finished (its answer follows).
    Done {
        /// The request's id.
        id: u64,
    },
    /// The profile's files changed (mods installed, removed, switched or trusted).
    ProfileChanged {
        /// Whether code mods changed, so the game offers Restart to apply.
        code_changed: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_read_as_the_channel_sends_them() {
        let op: Op = serde_json::from_str(
            r#"{"op":"install","args":{"id":"a.b","source":"s","version":"1.0.0","sha256":"00"}}"#,
        )
        .unwrap();
        assert!(matches!(op, Op::Install(Pick { ref id, .. }) if id == "a.b"));
        let op: Op = serde_json::from_str(r#"{"op":"sources","args":{}}"#).unwrap();
        assert_eq!(op, Op::Sources(SourcesArgs::default()));
        assert!(
            serde_json::from_str::<Op>(r#"{"op":"set_mods","args":{"mods":[{"id":"a","on":true,"granted":[]}]}}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<Op>(r#"{"op":"net","args":{}}"#).is_err());
        let e = serde_json::to_value(Event::Progress { id: 3, text: "x".into(), done: 1, total: 2 }).unwrap();
        assert_eq!(e["event"], "progress");
    }
}
