//! A mod's manifest, `mod.toml`, read and checked (the Modding API spec's sections 5.1 to 5.3, 9.8, 12.4 and 14.1).
//! Every field, default and rule is written for mod authors in `docs/modding/manifest.md`; the launcher keeps the
//! same rules and passes the same vectors (`game/crates/api/vectors/manifest.json`: which manifests are taken, and which
//! top-level field refuses the others). A change of a rule here is a change of those vectors and of that page.
//!
//! The text is judged by [`strict_json`]'s rules for it first (RFC 8259, UTF-8, no key twice, [`strict_json::MAX`] bytes),
//! then read with serde into a tree, then checked field by field into a [`ModManifest`]. A refusal names the
//! top-level field at fault ([`ManifestError::field`], `""` for the file itself), so the Mods tab and the launcher can
//! point at it.
//!
//! A folder's `mod.toml` ([`file`], the crate `mod-manifest`: every reader of a mod's folder finds it there) is read
//! into the JSON of the same value, and that JSON is judged here ([`parse_toml`]).
//!
//! Fields it does not know are ignored, `"$schema"` among them: the manifest's JSON Schema, which [`schema`] makes of
//! the same limits and tables, for an author's editor.
//!
//! Native mods are gone: a manifest that asks for the permission `native`, or
//! has a `native` block, is refused with [`permission::NATIVE_GONE`].

pub mod native;
pub mod normal;
pub mod permission;
pub mod schema;
pub mod setting;
pub mod version;

/// A mod folder's manifest file: which one, and its text as JSON.
pub use mod_manifest as file;

use serde_json::Value as J;

use crate::bindings::Permission;
pub use permission::ManifestPermission;
pub use setting::{SettingScope, SettingSpec, SettingType};
pub use version::{Dep, DepKind, DepOp, Version, id_valid};

/// Names in `"exports"`, at most.
pub const EXPORTS_MAX: usize = 256;
/// Origins in `"net"` (and `net:` permissions together), at most.
pub const NET_MAX: usize = 64;
/// Other mods' settings in `"reads"`, at most.
pub const READS_MAX: usize = 32;
/// Patterns in `"ipc"`, at most.
pub const IPC_MAX: usize = 32;
/// Flags in `"saveFlags"`, at most.
pub const SAVE_FLAGS_MAX: usize = 256;
/// The most bytes of a save flag's id.
pub const SAVE_FLAG_ID: usize = 64;

/// Which reader reads a manifest: what ids it may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// A mod the player installed: no `claysong/` or `system/` id.
    Player,
    /// The engine's own content: a `claysong/` id is allowed.
    Builtin,
    /// Claysong's own system mod, from the game folder's `system_mods/` (trusted by the build's table, never by this
    /// id): a `system/` id is allowed, and so are the system-only fields (`ipc`, `system`).
    System,
}

/// Why a manifest is refused: the top-level field at fault (`""` for the file itself) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    /// The top-level key at fault, `""` for the file itself.
    pub field: &'static str,
    /// What is wrong.
    pub message: String,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.field.is_empty() { f.write_str(&self.message) } else { write!(f, "{}: {}", self.field, self.message) }
    }
}

impl std::error::Error for ManifestError {}

impl ManifestError {
    /// The stable code of a refusal, for the launcher and the control bridge: 1 the file is not JSON or not an object,
    /// 2 a field is refused.
    #[must_use]
    pub fn code(&self) -> u16 {
        if self.field.is_empty() { 1 } else { 2 }
    }
}

pub(super) fn bad<T>(field: &'static str, message: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError { field, message: message.into() })
}

/// The interpreter a mod's code runs in. One today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// JavaScript (and TypeScript the game compiles).
    Js,
}

/// Whose game a mod's changes are, in a room (`"multiplayer"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Multiplayer {
    /// The player's own game only (the default).
    Local,
    /// Every player's.
    All,
    /// The host's.
    Host,
}

/// Whether a mod's saves are the game's own (`"saves"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saves {
    /// The game's own save slots (the default).
    Shared,
    /// Slots of its own.
    Separate,
}

/// What a save flag is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveFlagKind {
    /// 0 or 1.
    Switch,
    /// A whole number in its range.
    Counter,
}

/// A declared save flag (`"saveFlags"`, spec 9.6): the mod's own, kept with the save slot in its `storage.save` data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFlag {
    /// 1 to 64 of letters, digits, `.`, `_` and `-`.
    pub id: String,
    /// What it is.
    pub kind: SaveFlagKind,
    /// Its value until set: within its range (0 when that is in it, else the nearer end).
    pub default: i64,
    /// Its lowest (a switch's 0; a counter's 0 when not given).
    pub min: i64,
    /// Its highest (a switch's 1; a counter's 2147483647 when not given).
    pub max: i64,
}

/// How a system mod starts (its manifest's `"system"`; the build's table has the same).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemBlock {
    /// `"always"`: loads with no mod of the player's too; `"with-mods"` (the default): only beside one.
    pub always: bool,
    /// The player cannot switch it off.
    pub required: bool,
    /// `"titleSkip"`: one of its toggle settings that, on at the start, starts the run in the newest save past the
    /// title screen (`crate::title_skip`, armed at `game_init` before the game reads its title).
    pub title_skip: Option<String>,
}

/// A mod's manifest, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct ModManifest {
    /// `"owner/name"`.
    pub id: String,
    /// Its name as the Mods tab shows it.
    pub name: String,
    /// Its version.
    pub version: Version,
    /// Its licence, `None` when not given.
    pub license: Option<String>,
    /// Who made it, `None` when not given.
    pub author: Option<String>,
    /// What it does, a sentence or two, `None` when not given.
    pub description: Option<String>,
    /// Where its source can be read (`"sourceCode"`, an https:// address), `None` when not given.
    pub source_code: Option<String>,
    /// Its runtime, `None` for a mod of files alone.
    pub runtime: Option<Runtime>,
    /// Its entry module, a path inside the mod.
    pub entry: Option<String>,
    /// Its content module (spec 6.2), a path inside the mod.
    pub content: Option<String>,
    /// How many hook sites it declares (their contents are the hook reader's).
    pub sites: usize,
    /// The API version it was written for, `(major, minor)`.
    pub api: Option<(u32, u32)>,
    /// The game builds it is for (`["*"]` when not given).
    pub builds: Vec<String>,
    /// Its required permissions (with `net:<origin>` for each of `net`'s origins not listed).
    pub permissions: Vec<ManifestPermission>,
    /// Its optional permissions.
    pub optional_permissions: Vec<ManifestPermission>,
    /// Its dependencies, in order.
    pub dependencies: Vec<Dep>,
    /// The API features it requires.
    pub requires: Vec<String>,
    /// What it claims: what only one loading mod may hold.
    pub claims: Vec<String>,
    /// The mods it replaces.
    pub replaces: Vec<String>,
    /// The entry module's named exports other mods may call (spec 9.8).
    pub exports: Vec<String>,
    /// The origins it may reach.
    pub net: Vec<String>,
    /// (system mods) the local endpoints it may connect to.
    pub ipc: Vec<String>,
    /// Other mods' settings it reads (`"<mod>:<id>"`), with the permission `settings.read`.
    pub reads: Vec<String>,
    /// Whose game its changes are in a room.
    pub multiplayer: Multiplayer,
    /// Whether its saves are the game's.
    pub saves: Saves,
    /// Its declared settings, in `mod.toml`'s order.
    pub settings: Vec<SettingSpec>,
    /// Its declared save flags, in `mod.toml`'s order.
    pub save_flags: Vec<SaveFlag>,
    /// The language its texts are in when it has no other (`"USen"`).
    pub default_language: Option<String>,
    /// The game languages it adds (`"gameLanguages"`): choices of the Game language row, its texts in
    /// `languages/<id>/` (docs/modding/i18n.md#game-languages).
    pub game_languages: Vec<crate::game_languages::GameLanguage>,
    /// (system mods) its `"system"` block.
    pub system: Option<SystemBlock>,
    /// Its published snapshot's layout (`"snapshot"`): the values its rules and handlers read at a hit, empty when it
    /// declares none.
    pub snapshot: site_table::snapshot::Layout,
}

impl ModManifest {
    /// The network its grant may hold (`net:*`, `net.lan`, `net:<origin>`, as texts, each once): its **required**
    /// network permissions alone. One rule for what the game sends the network engine (a running mod's grants within
    /// these: an optional origin granted in the game is not sent) and how the builder's engine bounds it (these, as far
    /// as the player confirmed them in the builder's window, each part judged apart: build_driver::net).
    #[must_use]
    pub fn network(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in &self.permissions {
            let t = p.to_string();
            let net = t == "net.lan" || t.strip_prefix("net:").is_some_and(|o| !o.is_empty());
            if net && !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }

    /// Whether it lists `perm` among its required permissions.
    #[must_use]
    pub fn lists(&self, perm: Permission) -> bool {
        self.permissions.iter().any(|p| *p == perm)
    }

    /// Whether it asks for `perm`, required or optional.
    #[must_use]
    pub fn asks(&self, perm: Permission) -> bool {
        self.lists(perm) || self.optional_permissions.iter().any(|p| *p == perm)
    }

    /// Every permission it names: the required, then the optional (`true` for an optional one).
    pub fn all_permissions(&self) -> impl Iterator<Item = (&ManifestPermission, bool)> {
        self.permissions.iter().map(|p| (p, false)).chain(self.optional_permissions.iter().map(|p| (p, true)))
    }

    /// Whether it runs a script (a runtime and an entry module).
    #[must_use]
    pub fn has_script(&self) -> bool {
        self.runtime.is_some() && self.entry.as_deref().is_some_and(|e| !e.is_empty())
    }

    /// A setting it declares, by id, with its index.
    #[must_use]
    pub fn setting(&self, id: &str) -> Option<(usize, &SettingSpec)> {
        self.settings.iter().enumerate().find(|(_, s)| s.id == id)
    }

    /// A save flag it declares, by id.
    #[must_use]
    pub fn save_flag(&self, id: &str) -> Option<&SaveFlag> {
        self.save_flags.iter().find(|f| f.id == id)
    }
}

/// A string `twice` holds twice, by sorting (not each with every earlier one: lists can hold thousands).
pub(crate) fn twice<'a>(items: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut all: Vec<&str> = items.collect();
    all.sort_unstable();
    all.windows(2).find(|w| w[0] == w[1]).map(|w| w[0])
}

fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A relative path inside the mod: parts of 1 to 255 bytes between `/`, none `.` or `..`, no `\`, `:` or control
/// character, at most 1024 bytes.
fn path_ok(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && s.len() <= 1024
        && !s.bytes().any(|c| c == b'\\' || c == b':' || c < 0x20 || c == 0x7f)
        && s.split('/').all(|p| !p.is_empty() && p.len() <= 255 && p != "." && p != "..")
}

fn build_ok(s: &str) -> bool {
    s == "*" || ((8..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
}

/// An API feature's name: dotted parts, each starting with a lower-case letter, then letters, digits and `_`.
fn feature_ok(s: &str) -> bool {
    s.len() <= 128
        && s.split('.').all(|p| {
            p.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

fn claim_ok(s: &str) -> bool {
    s.as_bytes().first().is_some_and(|&c| version::lower_or_digit(c))
        && s.len() <= 128
        && s.bytes().all(|c| version::lower_or_digit(c) || b"_.:/-".contains(&c))
}

/// An export's name: a JavaScript identifier of ASCII letters, digits, `_` and `$`, not starting with a digit, at most
/// 64 bytes, and not `default`.
fn export_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.as_bytes()[0].is_ascii_digit()
        && s != "default"
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
}

fn net_decl_ok(s: &str) -> bool {
    s == "*" || permission::net_origin_ok(s)
}

fn save_flag_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= SAVE_FLAG_ID && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// An array of distinct strings, each taken by `ok`.
fn strings(field: &'static str, v: &J, ok: fn(&str) -> bool, what: &str) -> Result<Vec<String>, ManifestError> {
    let Some(a) = v.as_array() else { return bad(field, "not an array") };
    let mut out = Vec::with_capacity(a.len());
    for s in a {
        let Some(s) = s.as_str() else { return bad(field, "an entry that is not a string") };
        if !ok(s) {
            return bad(field, format!("\"{}\" is not {what}", short(s, 80)));
        }
        out.push(s.to_owned());
    }
    if let Some(t) = twice(out.iter().map(String::as_str)) {
        return bad(field, format!("\"{}\" twice", short(t, 80)));
    }
    Ok(out)
}

/// A permission's name a manifest may list: [`permission::known`], and never the removed `native`.
fn permission_ok(s: &str) -> bool {
    permission::known(s)
}

/// A manifest's list of permissions, each [`permission_ok`], parsed.
fn permissions_of(field: &'static str, v: &J) -> Result<Vec<ManifestPermission>, ManifestError> {
    let names = strings(field, v, permission_ok, "a permission")?;
    let list: Vec<ManifestPermission> = names.iter().filter_map(|n| ManifestPermission::parse(n)).collect();
    let shown: Vec<String> = list.iter().map(ToString::to_string).collect();
    if let Some(t) = twice(shown.iter().map(String::as_str)) {
        return bad(field, format!("\"{}\" twice", short(t, 80)));
    }
    Ok(list)
}

/// An optional string field: `None` when absent, refused when not a string.
fn opt_str<'a>(root: &'a serde_json::Map<String, J>, field: &'static str) -> Result<Option<&'a str>, ManifestError> {
    match root.get(field) {
        None => Ok(None),
        Some(J::String(s)) => Ok(Some(s)),
        Some(_) => bad(field, "not a string"),
    }
}

/// Whether `s` is a `sourceCode` address: `https://` and a host, at most 1024 bytes, no space or control character.
#[must_use]
pub fn source_url_ok(s: &str) -> bool {
    s.len() <= 1024
        && s.strip_prefix("https://").is_some_and(|rest| {
            !rest.is_empty() && !rest.starts_with('/') && s.chars().all(|c| !c.is_whitespace() && !c.is_control())
        })
}

fn req_str<'a>(root: &'a serde_json::Map<String, J>, field: &'static str) -> Result<&'a str, ManifestError> {
    opt_str(root, field)?.map_or_else(|| bad(field, "missing"), Ok)
}

/// The manifest of a `mod.toml`'s text (read as the JSON of the same value, then judged as [`parse`] judges that), or
/// why it is refused: a TOML syntax error names `mod.toml` and its line.
pub fn parse_toml(text: &[u8], reader: Reader) -> Result<ModManifest, ManifestError> {
    match file::to_json(text) {
        Ok(json) => parse(&json, reader),
        Err(e) => bad("", e.to_string()),
    }
}

/// The manifest of a manifest's JSON text (what [`file::to_json`] makes of a `mod.toml`), or why it is refused.
pub fn parse(text: &[u8], reader: Reader) -> Result<ModManifest, ManifestError> {
    if let Err(e) = strict_json::check(text, strict_json::Rules::MANIFEST) {
        return bad("", e.to_string());
    }
    let body = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
    let root: J = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return bad("", e.to_string()),
    };
    let Some(root) = root.as_object() else { return bad("", "the manifest is not a table") };
    read(root, reader)
}

#[allow(clippy::too_many_lines)]
fn read(root: &serde_json::Map<String, J>, reader: Reader) -> Result<ModManifest, ManifestError> {
    let system = reader == Reader::System;
    // (native mods are gone: said first, whatever else the manifest says)
    if root.contains_key("native") {
        return bad("native", permission::NATIVE_GONE);
    }
    for field in ["permissions", "optionalPermissions"] {
        if root
            .get(field)
            .and_then(J::as_array)
            .is_some_and(|a| a.iter().any(|p| p.as_str() == Some(permission::NATIVE)))
        {
            return bad(
                if field == "permissions" { "permissions" } else { "optionalPermissions" },
                permission::NATIVE_GONE,
            );
        }
    }

    let id = req_str(root, "id")?;
    if !id_valid(id) {
        return bad("id", format!("\"{}\" is not owner/name (a-z, 0-9, . _ -)", short(id, 80)));
    }
    if id.starts_with("claysong/") && reader != Reader::Builtin {
        return bad("id", "claysong/ is the engine's own");
    }
    // (system/: the mods that ship with Claysong, trusted by where they are installed and the build's hash of their
    // files, never by this id: one the player installs that names it is refused here, as a claysong/ one is)
    if id.starts_with("system/") && !system {
        return bad("id", "system/ is Claysong's own built-in mods");
    }
    let name = req_str(root, "name")?;
    if !setting::text_ok(name, 128) {
        return bad("name", "empty, longer than 128 bytes, or with a control character");
    }
    let ver = req_str(root, "version")?;
    let Some(version) = Version::parse(ver, false) else {
        return bad("version", format!("\"{}\" is not major.minor.patch", short(ver, 40)));
    };
    let text128 = |field: &'static str| -> Result<Option<String>, ManifestError> {
        match opt_str(root, field)? {
            None => Ok(None),
            Some(s) if setting::text_ok(s, 128) => Ok(Some(s.to_owned())),
            Some(_) => bad(field, "empty, longer than 128 bytes, or with a control character"),
        }
    };
    let license = text128("license")?;
    let author = text128("author")?;
    let description = match opt_str(root, "description")? {
        None => None,
        Some(s) if setting::text_ok(s, 1024) => Some(s.to_owned()),
        Some(_) => return bad("description", "empty, longer than 1024 bytes, or with a control character"),
    };
    // (where the mod's source can be read: a web page the launcher opens in a browser, so https alone)
    let source_code = match opt_str(root, "sourceCode")? {
        None => None,
        Some(s) if source_url_ok(s) => Some(s.to_owned()),
        Some(s) => return bad("sourceCode", format!("\"{}\" is not an https:// address", short(s, 80))),
    };
    let runtime = match opt_str(root, "runtime")? {
        None => None,
        Some("js") => Some(Runtime::Js),
        Some(s) => return bad("runtime", format!("\"{}\" is not a runtime (\"js\")", short(s, 40))),
    };
    // (the content module: run once at the start, before the game's first file, spec 6.2; a TypeScript one the game
    // compiles)
    let content = match opt_str(root, "content")? {
        None => None,
        Some(_) if runtime.is_none() => {
            return bad("content", "a content module without a runtime (it is JavaScript: runtime = \"js\")");
        }
        Some(s) => {
            let module = [".js", ".ts", ".mjs", ".tsx", ".mts"].iter().any(|x| s.len() > x.len() && s.ends_with(x));
            if !path_ok(s) || !module {
                return bad(
                    "content",
                    format!("\"{}\" is not a .js, .mjs, .ts, .tsx or .mts file inside the mod", short(s, 80)),
                );
            }
            Some(s.to_owned())
        }
    };
    let entry = match opt_str(root, "entry")? {
        Some(_) if runtime.is_none() => return bad("entry", "an entry without a runtime"),
        Some(s) if !path_ok(s) => return bad("entry", format!("\"{}\" is not a path inside the mod", short(s, 80))),
        Some(s) => Some(s.to_owned()),
        None if runtime.is_some() && content.is_none() => {
            return bad("entry", "missing (a mod with a runtime needs one, or a content module)");
        }
        None => None,
    };
    let sites = match root.get("sites") {
        None => 0,
        Some(J::Array(a)) => a.len(),
        Some(_) => return bad("sites", "not an array"),
    };
    let api = match opt_str(root, "api")? {
        Some(s) => {
            let parsed = version::number(s).and_then(|(major, rest)| {
                let rest = rest.strip_prefix('.')?;
                match version::number(rest) {
                    Some((minor, "")) => Some((major, minor)),
                    _ => None,
                }
            });
            match parsed {
                Some(a) => Some(a),
                None => return bad("api", format!("\"{}\" is not major.minor", short(s, 40))),
            }
        }
        None if runtime.is_some() || sites > 0 => {
            return bad("api", "missing (a mod with a runtime or sites needs one)");
        }
        None => None,
    };
    let mut builds = vec!["*".to_owned()];
    if let Some(g) = root.get("game") {
        let Some(g) = g.as_object() else { return bad("game", "not an object") };
        if let Some(b) = g.get("builds") {
            let list = strings("game", b, build_ok, "\"*\" or a build id (8 to 64 lower-case hex digits)")?;
            if list.is_empty() {
                return bad("game", "builds is empty");
            }
            if list.len() > 1 && list.iter().any(|b| b == "*") {
                return bad("game", "\"*\" and build ids together");
            }
            builds = list;
        }
    }
    let mut permissions = match root.get("permissions") {
        Some(v) => permissions_of("permissions", v)?,
        None => Vec::new(),
    };
    let optional_permissions = match root.get("optionalPermissions") {
        Some(v) => permissions_of("optionalPermissions", v)?,
        None => Vec::new(),
    };
    let shown: Vec<String> = permissions.iter().chain(&optional_permissions).map(ToString::to_string).collect();
    if let Some(t) = twice(shown.iter().map(String::as_str)) {
        return bad("optionalPermissions", format!("\"{}\" is in permissions too", short(t, 80)));
    }
    let mut dependencies = Vec::new();
    if let Some(v) = root.get("dependencies") {
        let Some(a) = v.as_array() else { return bad("dependencies", "not an array") };
        for d in a {
            let Some(d) = d.as_str() else { return bad("dependencies", "an entry that is not a string") };
            let dep = Dep::parse(d).or_else(|why| bad("dependencies", why))?;
            if dep.id == id {
                return bad("dependencies", "the mod names itself");
            }
            dependencies.push(dep);
        }
        if let Some(t) = twice(dependencies.iter().map(|d| d.id.as_str())) {
            return bad("dependencies", format!("\"{}\" twice", short(t, 80)));
        }
    }
    let requires = match root.get("requires") {
        Some(v) => strings("requires", v, feature_ok, "an API feature's name")?,
        None => Vec::new(),
    };
    let claims = match root.get("claims") {
        Some(v) => strings("claims", v, claim_ok, "a claim's name")?,
        None => Vec::new(),
    };
    let mut exports = Vec::new();
    if let Some(v) = root.get("exports") {
        exports = strings("exports", v, export_ok, "an export's name (a JavaScript name, not \"default\")")?;
        if exports.len() > EXPORTS_MAX {
            return bad("exports", format!("more than {EXPORTS_MAX} names"));
        }
        if !exports.is_empty() && runtime.is_none() {
            return bad("exports", "exports without a runtime (only a script exports)");
        }
    }
    // net: the origins it may reach. Each is a permission too, net:<origin> (net:* for "*"): required unless the
    // manifest lists it in optionalPermissions; added to permissions here, so the grant, the Mods tab and the resolver
    // see one list. A net: permission listed without a "net" entry declares its origin as well.
    let mut net = Vec::new();
    if let Some(v) = root.get("net") {
        net = strings("net", v, net_decl_ok, "\"*\" or an origin, \"wss://host[:port]\" or \"https://host[:port]\"")?;
        if net.len() > NET_MAX {
            return bad("net", format!("more than {NET_MAX} origins"));
        }
        if !net.is_empty() && runtime.is_none() {
            return bad("net", "net without a runtime (only a script talks to a server)");
        }
        for o in &net {
            let Some(perm) = ManifestPermission::parse(&format!("net:{o}")) else { continue };
            if !permissions.contains(&perm) && !optional_permissions.contains(&perm) {
                permissions.push(perm);
            }
        }
    }
    // ipc: the local endpoints it may connect to (claysong/ipc), system mods only for now, with the permission "ipc"
    // (and "ipc" needs them)
    let mut ipc = Vec::new();
    if let Some(v) = root.get("ipc") {
        if !system {
            return bad("ipc", "local IPC is for Claysong's own built-in mods, for now");
        }
        ipc = strings("ipc", v, permission::ipc_pattern_ok, "an endpoint pattern, \"unix:<path>\" or \"pipe:<name>\"")?;
        if ipc.is_empty() || ipc.len() > IPC_MAX {
            return bad("ipc", format!("1 to {IPC_MAX} endpoint patterns"));
        }
        if runtime.is_none() {
            return bad("ipc", "ipc without a runtime (only a script talks to another program)");
        }
        if !permissions.iter().any(|p| *p == Permission::Ipc) {
            return bad("ipc", "\"ipc\" needs the permission \"ipc\"");
        }
    }
    // reads: other mods' settings, read only, each named (the prompt and the Mods tab list them)
    let mut reads = Vec::new();
    if let Some(v) = root.get("reads") {
        reads = strings("reads", v, setting::read_ok, "another mod's setting, as \"<mod>:<id>\"")?;
        if reads.len() > READS_MAX {
            return bad("reads", format!("more than {READS_MAX} settings"));
        }
        if !reads.is_empty() && runtime.is_none() {
            return bad("reads", "reads without a runtime (only a script reads settings)");
        }
    }
    let asks = |p: Permission| permissions.iter().chain(&optional_permissions).any(|x| *x == p);
    if !reads.is_empty() && !asks(Permission::SettingsRead) {
        return bad("reads", "\"reads\" needs the permission \"settings.read\"");
    }
    if asks(Permission::SettingsRead) && reads.is_empty() {
        return bad("permissions", "the permission \"settings.read\" needs the settings it reads in \"reads\"");
    }
    if asks(Permission::Ipc) && ipc.is_empty() {
        return bad("permissions", "the permission \"ipc\" needs the endpoints in \"ipc\"");
    }
    // (what it adds is asked for when it is enabled: content.add, or content.patch for a module that only gives typed
    // patches)
    if content.is_some() && !permissions.iter().any(|p| *p == Permission::ContentAdd || *p == Permission::ContentPatch)
    {
        return bad(
            "content",
            "a content module needs \"content.add\" (or \"content.patch\", for typed patches alone) in \"permissions\"",
        );
    }
    let origins =
        permissions.iter().chain(&optional_permissions).filter(|p| p.is_origin() || **p == Permission::NetAny).count();
    if origins > NET_MAX {
        return bad("net", format!("more than {NET_MAX} origins with the net: permissions"));
    }
    // game data stays on the PC (spec 12.5): raw game data and a way off the PC are never held together
    let mut held_raw = None;
    let mut held_out = None;
    for p in permissions.iter().chain(&optional_permissions) {
        if p.schema().raw() {
            held_raw = Some(p);
        }
        if p.is_origin() || *p == Permission::NetAny || p.schema().off_pc() {
            held_out = Some(p);
        }
    }
    if let (Some(raw), Some(out)) = (held_raw, held_out) {
        return bad(
            "permissions",
            format!("{raw} cannot be held together with {out} (raw data stays on the PC, spec 12.5)"),
        );
    }
    let multiplayer = match opt_str(root, "multiplayer")? {
        None | Some("local") => Multiplayer::Local,
        Some("all") => Multiplayer::All,
        Some("host") => Multiplayer::Host,
        Some(s) => return bad("multiplayer", format!("\"{}\" is not \"local\", \"all\" or \"host\"", short(s, 40))),
    };
    if multiplayer == Multiplayer::Local {
        // (content.add: its world is not another's; actors.spawn and actors.remove: what it makes or takes away is in
        // everyone's world)
        for shared in [
            Permission::StateWrite,
            Permission::ItemsGrant,
            Permission::ContentAdd,
            Permission::ActorsSpawn,
            Permission::ActorsRemove,
        ] {
            if asks(shared) {
                let shared = shared.name();
                return bad(
                    "multiplayer",
                    format!("a mod with {shared} cannot be \"local\" (say \"all\" or \"host\")"),
                );
            }
        }
    }
    let saves = match opt_str(root, "saves")? {
        None | Some("shared") => Saves::Shared,
        Some("separate") => Saves::Separate,
        Some(s) => return bad("saves", format!("\"{}\" is not \"shared\" or \"separate\"", short(s, 40))),
    };
    let mut settings = Vec::new();
    if let Some(v) = root.get("settings") {
        let Some(a) = v.as_array() else { return bad("settings", "not an array") };
        // (a player's mod at most SETTINGS_MAX, a menu's worth; Claysong's own system mods hold the engine's, as many
        // as it has)
        if !system && a.len() > setting::SETTINGS_MAX {
            return bad("settings", format!("more than {} settings", setting::SETTINGS_MAX));
        }
        for x in a {
            settings.push(setting::read(x, system).or_else(|why| bad("settings", why))?);
        }
        if let Some(t) = twice(settings.iter().map(|s| s.id.as_str())) {
            return bad("settings", format!("the id \"{}\" twice", short(t, 80)));
        }
        // (a "shownIf" of the mod's own names one of its settings; another mod's is looked up when the rows are made)
        if let Some(s) = settings
            .iter()
            .find(|s| s.shown_if.as_deref().is_some_and(|o| !o.contains(':') && !settings.iter().any(|t| t.id == o)))
        {
            return bad("settings", format!("\"{}\": \"shownIf\" names no setting of the mod", short(&s.id, 80)));
        }
        if let Some(s) = settings.iter().find(|s| {
            s.locked_by
                .as_ref()
                .is_some_and(|l| !l.setting.contains(':') && !settings.iter().any(|t| t.id == l.setting))
        }) {
            return bad("settings", format!("\"{}\": \"lockedBy\" names no setting of the mod", short(&s.id, 80)));
        }
    }
    let save_flags = match root.get("saveFlags") {
        Some(v) => read_save_flags(v, asks(Permission::Storage))?,
        None => Vec::new(),
    };
    let snapshot = match root.get("snapshot") {
        None => site_table::snapshot::Layout::default(),
        Some(J::Object(o)) => {
            let mut pairs = Vec::new();
            for (k, v) in o {
                let Some(ty) = v.as_str() else {
                    return bad("snapshot", format!("{}: a type (\"f32\", \"u32[8]\"), as text", short(k, 40)));
                };
                pairs.push((k.as_str(), ty));
            }
            site_table::snapshot::Layout::parse(pairs).or_else(|e| bad("snapshot", e))?
        }
        Some(_) => return bad("snapshot", "not an object of names and types"),
    };
    let default_language = match opt_str(root, "defaultLanguage")? {
        None => None,
        Some(s) => {
            let b = s.as_bytes();
            let ok = b.len() == 4
                && b[0].is_ascii_uppercase()
                && b[1].is_ascii_uppercase()
                && b[2].is_ascii_lowercase()
                && b[3].is_ascii_lowercase();
            if !ok {
                return bad("defaultLanguage", format!("\"{}\" is not a language code like \"USen\"", short(s, 40)));
            }
            Some(s.to_owned())
        }
    };
    let game_languages = match root.get("gameLanguages") {
        None => Vec::new(),
        Some(v) => read_game_languages(v)?,
    };
    let replaces = match root.get("replaces") {
        None => Vec::new(),
        Some(J::String(s)) => {
            if !id_valid(s) {
                return bad("replaces", format!("\"{}\" is not a mod's id", short(s, 80)));
            }
            vec![s.clone()]
        }
        Some(v) => strings("replaces", v, id_valid, "a mod's id")?,
    };
    if replaces.iter().any(|r| r == id) {
        return bad("replaces", "the mod names itself");
    }
    // ("system": read for Claysong's own system mods only; a player's mod.toml's is never read)
    let system_block = if system { read_system(root.get("system"))? } else { None };
    if let Some(t) = system_block.as_ref().and_then(|b| b.title_skip.as_deref())
        && !settings.iter().any(|s| s.id == t && matches!(s.kind, setting::SettingType::Toggle))
    {
        return bad("system", format!("\"titleSkip\" names no toggle setting of the mod ({})", short(t, 40)));
    }
    Ok(ModManifest {
        id: id.to_owned(),
        name: name.to_owned(),
        version,
        license,
        author,
        description,
        source_code,
        runtime,
        entry,
        content,
        sites,
        api,
        builds,
        permissions,
        optional_permissions,
        dependencies,
        requires,
        claims,
        replaces,
        exports,
        net,
        ipc,
        reads,
        multiplayer,
        saves,
        settings,
        save_flags,
        default_language,
        game_languages,
        system: system_block,
        snapshot,
    })
}

/// `"gameLanguages"`: the game languages the mod adds, each `{id, name, base}` (docs/modding/i18n.md#game-languages).
fn read_game_languages(v: &J) -> Result<Vec<crate::game_languages::GameLanguage>, ManifestError> {
    use crate::game_languages::{self as gl, GameLanguage};
    let f = "gameLanguages";
    let Some(a) = v.as_array() else { return bad(f, "not an array") };
    if a.len() > gl::PER_MOD {
        return bad(f, format!("more than {} languages", gl::PER_MOD));
    }
    let mut out: Vec<GameLanguage> = Vec::with_capacity(a.len());
    for x in a {
        let Some(x) = x.as_object() else { return bad(f, "an entry that is not an object") };
        if let Some(k) = x.keys().find(|k| !matches!(k.as_str(), "id" | "name" | "base")) {
            return bad(f, format!("\"{}\" is not a field of a language (id, name, base)", short(k, 40)));
        }
        let Some(id) = x.get("id").and_then(J::as_str) else {
            return bad(f, "a language without an \"id\" (a string)");
        };
        if !gl::code_ok(id) {
            return bad(f, format!("\"{}\" is not a language code (\"sv\", \"en-US-x-retold\")", short(id, 40)));
        }
        if let Some(c) = gl::stock(id) {
            return bad(f, format!("\"{id}\" is the game's own language {c}: a language added has an id of its own"));
        }
        if out.iter().any(|l| l.id.eq_ignore_ascii_case(id)) {
            return bad(f, format!("\"{id}\" twice"));
        }
        let name = match x.get("name").and_then(J::as_str) {
            Some(n) if !n.trim().is_empty() && n.len() <= gl::NAME_MAX && !n.chars().any(char::is_control) => n,
            _ => return bad(f, format!("\"{id}\": \"name\" is a name of 1 to {} bytes, on one line", gl::NAME_MAX)),
        };
        let base = match x.get("base").and_then(J::as_str).and_then(gl::stock) {
            Some(b) => b,
            None => {
                return bad(
                    f,
                    format!("\"{id}\": \"base\" is one of the game's languages (\"en-US\", \"fr\", \"ja\")"),
                );
            }
        };
        out.push(GameLanguage { id: id.to_owned(), name: name.to_owned(), base: base.to_owned() });
    }
    Ok(out)
}

fn read_system(v: Option<&J>) -> Result<Option<SystemBlock>, ManifestError> {
    let Some(v) = v else { return Ok(None) };
    let Some(o) = v.as_object() else { return bad("system", "not an object") };
    let always = match o.get("enabled").map(J::as_str) {
        None | Some(Some("with-mods")) => false,
        Some(Some("always")) => true,
        _ => return bad("system", "\"enabled\" is \"always\" or \"with-mods\""),
    };
    let required = match o.get("required") {
        None => false,
        Some(r) => match r.as_bool() {
            Some(r) => r,
            None => return bad("system", "\"required\" is true or false"),
        },
    };
    let title_skip = match o.get("titleSkip") {
        None => None,
        Some(t) => match t.as_str() {
            Some(t) if !t.is_empty() && t.len() <= 64 => Some(t.to_owned()),
            _ => return bad("system", "\"titleSkip\" is a setting's id"),
        },
    };
    Ok(Some(SystemBlock { always, required, title_skip }))
}

fn whole32(v: &J) -> Option<i64> {
    v.as_f64().filter(|n| n.fract() == 0.0 && *n >= -2_147_483_648.0 && *n <= 2_147_483_647.0).map(|n| n as i64)
}

/// `"saveFlags"`: the mod's own flags kept with the save slot (spec 9.6; `docs/modding/storage.md#save-flags`).
fn read_save_flags(v: &J, storage: bool) -> Result<Vec<SaveFlag>, ManifestError> {
    let f = "saveFlags";
    let Some(a) = v.as_array() else { return bad(f, "not an array") };
    if a.len() > SAVE_FLAGS_MAX {
        return bad(f, format!("more than {SAVE_FLAGS_MAX} flags"));
    }
    let mut out = Vec::with_capacity(a.len());
    for x in a {
        let Some(x) = x.as_object() else { return bad(f, "an entry that is not an object") };
        let Some(id) = x.get("id").and_then(J::as_str) else { return bad(f, "a flag without an \"id\" (a string)") };
        if !save_flag_id_ok(id) {
            return bad(
                f,
                format!("\"{}\" is not a flag's id (1 to {SAVE_FLAG_ID} of letters, digits, . _ -)", short(id, 80)),
            );
        }
        let kind = match x.get("kind").and_then(J::as_str) {
            Some("switch") => SaveFlagKind::Switch,
            Some("counter") => SaveFlagKind::Counter,
            _ => return bad(f, format!("\"{id}\": \"kind\" is \"switch\" or \"counter\"")),
        };
        let (lo, hi, def) = (x.get("min"), x.get("max"), x.get("default"));
        if kind == SaveFlagKind::Switch && (lo.is_some() || hi.is_some()) {
            return bad(f, format!("\"{id}\": a switch has no \"min\" or \"max\" (it is 0 or 1)"));
        }
        let (lo, hi) = (lo.map(whole32), hi.map(whole32));
        if matches!(lo, Some(None)) || matches!(hi, Some(None)) {
            return bad(f, format!("\"{id}\": \"min\" and \"max\" are whole numbers of 32 bits"));
        }
        let (min, max) = match kind {
            SaveFlagKind::Switch => (0, 1),
            SaveFlagKind::Counter => (lo.flatten().unwrap_or(0), hi.flatten().unwrap_or(2_147_483_647)),
        };
        if min > max {
            return bad(f, format!("\"{id}\": \"min\" is more than \"max\""));
        }
        let default = match def {
            None => {
                if min > 0 {
                    min
                } else if max < 0 {
                    max
                } else {
                    0
                }
            }
            Some(d) => match d.as_f64().filter(|n| n.fract() == 0.0 && *n >= min as f64 && *n <= max as f64) {
                Some(n) => n as i64,
                None => return bad(f, format!("\"{id}\": its default is a whole number from {min} to {max}")),
            },
        };
        out.push(SaveFlag { id: id.to_owned(), kind, default, min, max });
    }
    if let Some(t) = twice(out.iter().map(|x| x.id.as_str())) {
        return bad(f, format!("the id \"{}\" twice", short(t, 80)));
    }
    if !out.is_empty() && !storage {
        return bad(f, "save flags need \"storage\" in \"permissions\" (they are kept in storage.save)");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every case of `game/crates/api/vectors/manifest.json`, the launcher's too: taken, or refused naming its field.
    #[test]
    fn the_shared_vectors() {
        let text = include_str!("../../vectors/manifest.json");
        let v: J = serde_json::from_str(text).unwrap();
        let mut failures = Vec::new();
        for case in v["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let body = match case.get("text") {
                Some(t) => t.as_str().unwrap().to_owned(),
                None => serde_json::to_string(&case["manifest"]).unwrap(),
            };
            let got = parse(body.as_bytes(), Reader::Player);
            let want_valid = case["valid"].as_bool().unwrap();
            match (&got, want_valid) {
                (Ok(_), true) => {}
                (Err(e), false) => {
                    let want_field = case.get("field").and_then(J::as_str).unwrap_or("");
                    if e.field != want_field {
                        failures.push(format!("{name}: refused at {:?}, not {want_field:?}: {e}", e.field));
                    }
                }
                (Ok(_), false) => failures.push(format!("{name}: taken, should be refused")),
                (Err(e), true) => failures.push(format!("{name}: refused: {e}")),
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    fn m(extra: &str) -> Result<ModManifest, ManifestError> {
        let t = format!("{{\"id\":\"a/b\",\"name\":\"B\",\"version\":\"1.0.0\"{extra}}}");
        parse(t.as_bytes(), Reader::Player)
    }

    #[test]
    fn a_players_mod_has_at_most_64_settings_and_a_system_mod_any_number() {
        let settings = |n: usize| {
            let list: Vec<String> =
                (0..n).map(|i| format!("{{\"id\":\"s{i}\",\"type\":\"toggle\",\"label\":\"S\"}}")).collect();
            format!(",\"settings\":[{}]", list.join(","))
        };
        assert!(m(&settings(setting::SETTINGS_MAX)).is_ok());
        assert_eq!(m(&settings(setting::SETTINGS_MAX + 1)).unwrap_err().field, "settings", "a player's mod");
        let t = format!(
            "{{\"id\":\"system/b\",\"name\":\"B\",\"version\":\"1.0.0\"{}}}",
            settings(setting::SETTINGS_MAX * 3)
        );
        assert!(
            parse(t.as_bytes(), Reader::System).is_ok(),
            "a system mod: {:?}",
            parse(t.as_bytes(), Reader::System).err()
        );
    }

    #[test]
    fn a_snapshot_is_read_as_its_layout() {
        let man = m(",\"snapshot\":{\"speed\":\"f32\",\"heights\":\"u32[4]\"}").unwrap();
        assert_eq!(man.snapshot.words(), 5);
        assert_eq!(man.snapshot.field("speed").map(|f| f.ty), Some(site_table::snapshot::SnapType::F32));
        assert!(m("").unwrap().snapshot.is_empty());
        for bad in ["[]", "{\"speed\":3}", "{\"speed\":\"f16\"}", "{\"Speed\":\"f32\"}"] {
            assert_eq!(m(&format!(",\"snapshot\":{bad}")).unwrap_err().field, "snapshot", "{bad}");
        }
    }

    #[test]
    fn native_mods_are_refused_saying_so() {
        let e = m(",\"permissions\":[\"native\"]").unwrap_err();
        assert_eq!(e.field, "permissions");
        assert!(e.message.contains("no longer supported"), "{e}");
        let e = m(",\"native\":{\"sources\":[\"a.c\"]}").unwrap_err();
        assert_eq!(e.field, "native");
        assert!(e.message.contains("no longer supported"));
        assert_eq!(m(",\"optionalPermissions\":[\"native\"]").unwrap_err().field, "optionalPermissions");
    }

    #[test]
    fn net_entries_become_permissions() {
        let man = m(",\"api\":\"0.3\",\"runtime\":\"js\",\"entry\":\"main.js\",\"net\":[\"wss://a.org\",\"*\"],\"optionalPermissions\":[\"net:*\"]").unwrap();
        assert_eq!(man.permissions, [ManifestPermission::Net("wss://a.org".into())]);
        assert_eq!(man.optional_permissions, [ManifestPermission::Plain(Permission::NetAny)]);
    }

    #[test]
    fn system_fields_are_the_system_readers() {
        let t = "{\"id\":\"system/x\",\"name\":\"X\",\"version\":\"1.0.0\",\"system\":{\"enabled\":\"always\",\"required\":true}}";
        assert_eq!(parse(t.as_bytes(), Reader::Player).unwrap_err().field, "id");
        let s = parse(t.as_bytes(), Reader::System).unwrap();
        assert_eq!(s.system, Some(SystemBlock { always: true, required: true, title_skip: None }));
    }

    #[test]
    fn the_file_itself_and_its_limit() {
        assert_eq!(parse(b"[]", Reader::Player).unwrap_err().field, "");
        let big = vec![b' '; strict_json::MAX + 1];
        assert_eq!(parse(&big, Reader::Player).unwrap_err().field, "");
    }

    #[test]
    fn save_flags() {
        let ok = m(",\"permissions\":[\"storage\"],\"saveFlags\":[{\"id\":\"met\",\"kind\":\"switch\"},{\"id\":\"n\",\"kind\":\"counter\",\"min\":5,\"max\":9}]").unwrap();
        assert_eq!(ok.save_flags[1].default, 5, "the nearer end when 0 is outside");
        assert_eq!(m(",\"saveFlags\":[{\"id\":\"met\",\"kind\":\"switch\"}]").unwrap_err().field, "saveFlags");
    }
}
