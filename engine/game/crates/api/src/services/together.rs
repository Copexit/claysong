//! `claysong/mods`' calls, events and registries between mods (Modding API spec 9.8; `docs/modding/mods-together.md`),
//! the host's half of `game/modapi/together/runtime.js`.
//!
//! Everything between two mods goes through here, which copies the values (JSON text: [`Json`]) and knows who is
//! calling. A call to another mod's export is queued and made at the together step of the acquire phase
//! ([`Services::together_step`]), in the callee's runtime ([`ScriptHost::export_call`]) with the caller's id as
//! `caller()`; its answer settles the caller's promise in the same step (a few rounds, so a call made while answering
//! is answered too), and its time is charged to the caller's frame. Events and registries' changes are heard at the
//! same step, in the mods' load order. Nothing crosses from a mod holding raw game data to one holding a way off the
//! PC (spec 12.5).
//!
//! The service is on the main thread (`RefCell`), and never holds its borrow across a call into a runtime: the step
//! takes what it runs out of the queue first.

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use game_sites::MainThread;

use crate::bindings::Permission;
use crate::call::{CallCx, Context, HeapCharge, ModId};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::LiveKey;
use crate::manifest::{DepKind, ModManifest, id_valid};
use crate::script::{ExportCall, ExportOutcome, ScriptHost};
use crate::value::{Json, VALUE_BYTES, Value};

use super::Services;

/// A call's arguments, an answer or an event's data, as JSON, at most (`MODTG_CALL_BYTES`).
pub const CALL_BYTES: usize = VALUE_BYTES;
/// A registry entry, as JSON, at most.
pub const ENTRY_BYTES: usize = 64 << 10;
/// Events one mod emits in a frame.
pub const EMITS_A_FRAME: usize = 256;
/// Event names one mod listens to.
pub const LISTENS: usize = 256;
/// Registries in all.
pub const REGISTRIES: usize = 4096;
/// Registries one mod makes.
pub const REGS_A_MOD: usize = 16;
/// One mod's entries in all registries together, as JSON.
pub const REG_BYTES: usize = 1 << 20;
/// Entries one mod has in one registry.
pub const REG_ENTRIES: usize = 256;
/// Arguments of a call.
pub const ARGS: usize = 16;
/// Rounds of calls and answers in one frame's step: the rest wait for the next frame.
pub const ROUNDS: usize = 8;
/// Claysong's own registries, made at the start.
pub const BUILT_IN_REGISTRIES: [&str; 7] = ["keybinds", "hud", "markers", "commands", "items", "locations", "actors"];

/// What a queued value costs its sender's heap besides its text (the C's `sizeof` of its record).
const QUEUED_OVERHEAD: usize = 64;

/// A call, an answer or a load, queued for the step.
#[derive(Debug)]
pub enum Queued {
    /// A call of `callee`'s export `name` by `caller`.
    Call {
        /// The mod that calls.
        caller: ModId,
        /// The mod called.
        callee: ModId,
        /// The export.
        name: String,
        /// The arguments, a JSON array.
        args: Json,
        /// The caller's promise.
        promise: u64,
        /// The arguments came from a mod with raw game data.
        raw: bool,
        /// The caller's heap, paying for the arguments while they wait.
        charge: Option<HeapCharge>,
    },
    /// An export's answer for its caller.
    Answer {
        /// The mod that called.
        caller: ModId,
        /// The mod that answered.
        callee: ModId,
        /// The export.
        name: String,
        /// The caller's promise.
        promise: u64,
        /// The value, or the error the promise is rejected with.
        result: Result<Json, ApiError>,
        /// The answer came from a mod with raw game data.
        raw: bool,
        /// The caller's heap, paying for the answer while it waits.
        charge: Option<HeapCharge>,
    },
    /// `load(id)`: the callee's export names, or null.
    Load {
        /// The mod that asks.
        caller: ModId,
        /// The mod asked of.
        callee: ModId,
        /// The caller's promise.
        promise: u64,
    },
}

/// An event emitted, until it is heard.
#[derive(Debug)]
struct Emit {
    from: ModId,
    name: String,
    data: Json,
    raw: bool,
    _charge: Option<HeapCharge>,
}

#[derive(Debug)]
struct Entry {
    owner: ModId,
    n: u32,
    json: Json,
    raw: bool,
    key: LiveKey,
}

#[derive(Debug)]
struct Registry {
    name: String,
    /// The mod that made it (`None`: one of Claysong's): only a mod makes its own registries.
    owner: Option<ModId>,
    entries: Vec<Entry>,
    watchers: Vec<(ModId, LiveKey)>,
    next_n: u32,
    dirty: bool,
}

impl Registry {
    fn new(name: &str, owner: Option<ModId>) -> Self {
        Registry { name: name.to_owned(), owner, entries: Vec::new(), watchers: Vec::new(), next_n: 0, dirty: false }
    }
}

/// What an export's pending promise answers to.
#[derive(Debug)]
struct Awaiting {
    caller: ModId,
    callee: ModId,
    name: String,
    promise: u64,
}

/// One mod's part: the event names it listens to, its emits this frame.
#[derive(Debug, Default)]
struct ModTogether {
    listens: BTreeMap<String, LiveKey>,
    emit_frame: u64,
    emits: usize,
}

/// The together service's state (`Services::together`).
#[derive(Debug)]
pub(crate) struct TogetherService {
    queue: VecDeque<Queued>,
    later: VecDeque<Queued>,
    emits: VecDeque<Emit>,
    registries: Vec<Registry>,
    awaiting: BTreeMap<u64, Awaiting>,
    next_key: u64,
    mods: BTreeMap<ModId, ModTogether>,
    resolved: BTreeMap<ModId, Arc<ModManifest>>,
    /// The same manifests in the order they were set: the frame's check walks it beside the loader's rows, with no
    /// look-up by id.
    resolved_order: Vec<Arc<ModManifest>>,
}

impl Default for TogetherService {
    fn default() -> Self {
        TogetherService {
            queue: VecDeque::new(),
            later: VecDeque::new(),
            emits: VecDeque::new(),
            registries: BUILT_IN_REGISTRIES.iter().map(|n| Registry::new(n, None)).collect(),
            awaiting: BTreeMap::new(),
            next_key: 0,
            mods: BTreeMap::new(),
            resolved: BTreeMap::new(),
            resolved_order: Vec::new(),
        }
    }
}

impl TogetherService {
    fn registry(&self, name: &str) -> Option<usize> {
        self.registries.iter().position(|r| r.name == name)
    }

    fn entry_gone(&mut self, name: &str, owner: &ModId, n: u32) {
        if let Some(r) = self.registries.iter_mut().find(|r| r.name == name) {
            let before = r.entries.len();
            r.entries.retain(|e| !(e.n == n && &e.owner == owner));
            r.dirty |= r.entries.len() != before;
        }
    }

    fn watch_gone(&mut self, name: &str, who: &ModId) {
        if let Some(r) = self.registries.iter_mut().find(|r| r.name == name) {
            r.watchers.retain(|(w, _)| w != who);
        }
    }

    fn listen_gone(&mut self, who: &ModId, full: &str) {
        if let Some(t) = self.mods.get_mut(who) {
            t.listens.remove(full);
        }
    }

    fn listens(&self, who: &ModId, full: &str) -> bool {
        self.mods.get(who).is_some_and(|t| t.listens.contains_key(full))
    }

    fn key(&mut self) -> u64 {
        self.next_key += 1;
        self.next_key
    }

    fn not_running_answer(caller: ModId, callee: ModId, name: String, promise: u64, why: &str) -> Queued {
        let message = format!("{callee} {why}");
        Queued::Answer {
            result: Err(ApiError::mod_call(callee.as_str(), "not-running", message)),
            caller,
            callee,
            name,
            promise,
            raw: false,
            charge: None,
        }
    }
}

// ---- names

/// An event's or a registry's own part: a lower-case letter, then letters and digits, at most 64.
#[must_use]
pub fn local_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 64 && b[0].is_ascii_lowercase() && b[1..].iter().all(u8::is_ascii_alphanumeric)
}

/// `"owner/name:local"`: the mod's id part when it is one.
#[must_use]
pub fn full_ok(s: &str) -> Option<&str> {
    let (id, local) = s.rsplit_once(':')?;
    (!id.is_empty() && id.len() <= 129 && local_ok(local) && id_valid(id)).then_some(id)
}

/// A registry's name: one of Claysong's, or `"owner/name:local"`.
#[must_use]
pub fn registry_ok(s: &str) -> bool {
    BUILT_IN_REGISTRIES.contains(&s) || full_ok(s).is_some()
}

/// A value of the value model as the JSON that crosses between mods: `Err` with why it cannot cross. A value the
/// adapter refused arrives as `Value::Text` with why (crate `script`'s natives).
pub(crate) fn crossing(v: &Value) -> Result<Json, String> {
    let plain = |j: serde_json::Value| Json::from_value(&j).map_err(|e| e.message);
    match v {
        Value::Json(j) => Ok(j.clone()),
        Value::Null => Ok(Json::null()),
        Value::Bool(b) => plain(serde_json::Value::Bool(*b)),
        Value::Int(i) => plain(serde_json::Value::from(*i)),
        Value::Number(x) => serde_json::Number::from_f64(*x)
            .map(serde_json::Value::Number)
            .ok_or_else(|| "is not a finite number".to_owned())
            .and_then(plain),
        Value::String(s) => plain(serde_json::Value::String(s.clone())),
        Value::Text(why) => Err(why.clone()),
        Value::Bytes(_) => Err("is bytes (a Uint8Array): no value of JSON's".into()),
        Value::Handle(_) => Err("is a handle: only values cross between mods".into()),
        Value::Callback(_) => Err("is a function: only values cross between mods".into()),
        Value::Record(_) | Value::List(_) => Err("is not a value of JSON's".into()),
    }
}

/// What the step does with a call or an answer.
enum Ran {
    Done,
    Wait(Queued),
}

impl Services {
    // ---- what an import or a call links against

    /// The manifests of every mod the resolver chose and of every system mod of the build's table: what an import
    /// or a call links against (the loader's view, set after each resolve; the same set again changes nothing).
    pub fn set_resolved(&self, mods: Vec<(ModId, Arc<ModManifest>)>) {
        let mut t = self.together.borrow_mut();
        t.resolved_order = mods.iter().map(|(_, m)| Arc::clone(m)).collect();
        let same = t.resolved.len() == mods.len()
            && mods.iter().all(|(id, m)| t.resolved.get(id).is_some_and(|o| Arc::ptr_eq(o, m)));
        if !same {
            t.resolved = mods.into_iter().collect();
        }
    }

    /// Whether the manifests linked against are these already, in the order last set (each the same manifest, so
    /// the same mod's): the frame's check, with no list made and no look-up; [`Services::set_resolved`] only when not.
    #[must_use]
    pub fn resolved_is<'a>(&self, mods: impl Iterator<Item = (&'a str, Arc<ModManifest>)>) -> bool {
        let t = self.together.borrow();
        let mut n = 0;
        for (_, m) in mods {
            if !t.resolved_order.get(n).is_some_and(|o| Arc::ptr_eq(o, &m)) {
                return false;
            }
            n += 1;
        }
        n == t.resolved_order.len()
    }

    /// The manifest an import or a call of `id` links against.
    fn linked(&self, id: &str) -> Option<Arc<ModManifest>> {
        self.together.borrow().resolved.get(id).cloned()
    }

    fn dep_kind(&self, importer: &ModId, id: &str) -> Option<DepKind> {
        let m = self.manifest(importer.as_str())?;
        m.dependencies.iter().find(|d| d.id == id).map(|d| d.kind)
    }

    /// `import "mod:<id>"` of `importer` checked: the callee's exports, or why not (thrown as a `ReferenceError`).
    /// Refused in a worker and in the content module (`context`), and unless `id` is a required or unordered
    /// dependency of the importer's manifest, or an optional one on a system mod (the build's: its exports are known
    /// while it is off).
    pub fn import_ok(&self, importer: &ModId, context: Context, id: &str) -> Result<Vec<String>, String> {
        match context {
            Context::Worker => {
                return Err(format!("import \"mod:{id}\" in a worker: a worker calls no other mod (its mod does)"));
            }
            Context::Content => {
                return Err(format!("import \"mod:{id}\" in the content module: it runs before any mod does"));
            }
            Context::Mod => {}
        }
        if !id_valid(id) {
            return Err(format!("import \"mod:{id}\": not a mod's id (owner/name)"));
        }
        let kind = self.dep_kind(importer, id);
        let optional = matches!(kind, Some(DepKind::Optional | DepKind::Hidden));
        let system_optional = optional && id.starts_with("system/") && self.linked(id).is_some();
        if optional && !system_optional {
            return Err(format!(
                "import \"mod:{id}\": an optional dependency is not imported (it may not be there): use `await \
                 load(\"{id}\")` of \"claysong/mods\", which gives its exports or null"
            ));
        }
        if !matches!(kind, Some(DepKind::Required | DepKind::Unordered)) && !system_optional {
            return Err(format!(
                "import \"mod:{id}\": {id} is not one of {importer}'s dependencies (its manifest's \"dependencies\" names \
                 the mods it imports)"
            ));
        }
        self.linked(id).map(|m| m.exports.clone()).ok_or_else(|| format!("import \"mod:{id}\": {id} does not load"))
    }

    /// Whether a mod holds a permission by its manifest's name (`items.grant`, `net:wss://x.org`, `net:*`): what an
    /// export's `guard` asks of its caller.
    #[must_use]
    pub fn holds_by_name(&self, id: &ModId, permission: &str) -> bool {
        self.holds(id, permission)
    }

    /// Whether a mod's manifest holds raw data (a permission whose `raw` is set: `memory.read`, `romfs.read`,
    /// `stats.system`; in either list).
    #[must_use]
    pub fn raw_data(&self, id: &ModId) -> bool {
        self.manifest(id.as_str())
            .is_some_and(|m| m.permissions.iter().chain(&m.optional_permissions).any(|p| p.schema().raw()))
    }

    /// Whether a mod holds a way off the PC (spec 12.5): granted any origin, `net:*`, or a permission whose `off_pc`
    /// is set.
    #[must_use]
    pub fn has_net(&self, id: &ModId) -> bool {
        let g = self.perms.borrow().running_grants(id.as_str());
        g.iter().any(|p| p.is_origin() || *p == Permission::NetAny || p.schema().off_pc())
    }

    // ---- the natives (crate `script`'s `NATIVES`, group Together)

    /// `load(id)`: a promise of `id`'s export names (null when it does not run), at the next step.
    pub fn together_load(&self, cx: &mut CallCx<'_>, id: &str) -> ApiResult<Value> {
        in_mod(cx, "load()")?;
        let kind = self.dep_kind(cx.mod_id, id);
        if kind.is_none() || kind == Some(DepKind::Incompatible) {
            return Err(ApiError::argument(format!(
                "claysong/mods load(\"{id}\"): not one of {}'s dependencies (a mod loads only what its manifest names; \
                 \"? {id}\" for an optional one)",
                cx.mod_id
            )));
        }
        let promise = cx.host.promise().id();
        self.together.borrow_mut().queue.push_back(Queued::Load {
            caller: cx.mod_id.clone(),
            callee: ModId::new(id),
            promise,
        });
        Ok(Value::Null)
    }

    /// `call(id, name, args)`: a promise of the export's answer, the call made at the next step. Its refusals reject
    /// the promise (the native member `rejects`).
    pub fn together_call(&self, cx: &mut CallCx<'_>, id: &str, name: &str, args: &Value) -> ApiResult<Value> {
        in_mod(cx, "a call to another mod")?;
        let kind = self.dep_kind(cx.mod_id, id);
        if kind.is_none() || kind == Some(DepKind::Incompatible) {
            return Err(ApiError::mod_call(
                id,
                "refused",
                format!(
                    "{id} is not one of {}'s dependencies: a mod calls only the mods its manifest names",
                    cx.mod_id
                ),
            ));
        }
        if !self.linked(id).is_some_and(|m| m.exports.iter().any(|e| e == name)) {
            return Err(ApiError::mod_call(
                id,
                "no-export",
                format!("{id} exports no \"{name}\" (its manifest's exports)"),
            ));
        }
        let args = match args {
            Value::Null => Json::parse("[]")?,
            other => crossing(other).map_err(|why| {
                ApiError::mod_call(
                    id,
                    "value",
                    format!(
                        "a call to {id}'s {name}: {why} (values only cross between mods: no functions, no class instances)"
                    ),
                )
            })?,
        };
        let n = match args.to_value() {
            Ok(serde_json::Value::Array(a)) => a.len(),
            _ => usize::MAX,
        };
        if n > ARGS {
            return Err(ApiError::argument(format!("a call to {id}'s {name}: at most {ARGS} arguments")));
        }
        let promise = cx.host.promise().id();
        let charge = cx.host.charge(args.as_str().len() + QUEUED_OVERHEAD);
        if charge.is_none() {
            return Err(ApiError::limit(format!(
                "a call to {id}'s {name}: its arguments do not fit in the mod's heap"
            )));
        }
        let raw = self.raw_data(cx.mod_id);
        self.together.borrow_mut().queue.push_back(Queued::Call {
            caller: cx.mod_id.clone(),
            callee: ModId::new(id),
            name: name.to_owned(),
            args,
            promise,
            raw,
            charge,
        });
        Ok(Value::Null)
    }

    /// `listen(full, on)`: the mod hears (or no longer hears) another mod's event of that full name at the step.
    pub fn together_listen(&self, cx: &mut CallCx<'_>, full: &str, on: bool) -> ApiResult<Value> {
        let main = in_mod(cx, "event()")?;
        if full_ok(full).is_none() {
            return Err(ApiError::argument(format!("claysong/mods event(): \"{full}\" is not an event's name")));
        }
        let me = cx.mod_id.clone();
        if on {
            {
                let t = self.together.borrow();
                if t.listens(&me, full) {
                    return Ok(Value::Null);
                }
                if t.mods.get(&me).is_some_and(|m| m.listens.len() >= LISTENS) {
                    return Err(ApiError::limit(format!("a mod may listen to {LISTENS} mods' events at once")));
                }
            }
            let (who, name) = (me.clone(), full.to_owned());
            let key = self.live_add(main, &me, format!("listens to {full}"), move |s, _| {
                s.together.borrow_mut().listen_gone(&who, &name);
            });
            self.together.borrow_mut().mods.entry(me).or_default().listens.insert(full.to_owned(), key);
        } else {
            let key = self.together.borrow_mut().mods.get_mut(&me).and_then(|m| m.listens.remove(full));
            if let Some(k) = key {
                self.live_end(k);
            }
        }
        Ok(Value::Null)
    }

    /// `emit(local, data)`: the mod's own event `"<id>:<local>"` emitted, heard by its listeners at the step.
    pub fn together_emit(&self, cx: &mut CallCx<'_>, local: &str, data: &Value) -> ApiResult<Value> {
        in_mod(cx, "emit()")?;
        if !local_ok(local) {
            return Err(ApiError::argument(format!("claysong/mods emit(): \"{local}\" is not an event's short name")));
        }
        let full = format!("{}:{local}", cx.mod_id);
        let frame = self.frame_no.get();
        {
            let mut t = self.together.borrow_mut();
            let m = t.mods.entry(cx.mod_id.clone()).or_default();
            if m.emit_frame != frame {
                m.emit_frame = frame;
                m.emits = 0;
            }
            if m.emits >= EMITS_A_FRAME {
                return Err(ApiError::limit(format!("a mod may emit {EMITS_A_FRAME} events a frame")));
            }
        }
        let data = crossing(data).map_err(|why| {
            ApiError::argument(format!("event \"{full}\" emit(): {why} (an event's data is a value)"))
        })?;
        let charge = cx.host.charge(data.as_str().len() + QUEUED_OVERHEAD);
        if charge.is_none() {
            return Err(ApiError::limit(format!("event \"{full}\" emit(): its data does not fit in the mod's heap")));
        }
        let raw = self.raw_data(cx.mod_id);
        let mut t = self.together.borrow_mut();
        if let Some(m) = t.mods.get_mut(cx.mod_id) {
            m.emits += 1;
        }
        t.emits.push_back(Emit { from: cx.mod_id.clone(), name: full, data, raw, _charge: charge });
        Ok(Value::Null)
    }

    /// The registry `who` adds to or watches: an existing one, one of Claysong's, or one of its own made now.
    fn registry_for(t: &mut TogetherService, who: &ModId, name: &str) -> ApiResult<usize> {
        if let Some(i) = t.registry(name) {
            return Ok(i);
        }
        // (registry_ok checked it is "owner/name:reg"; Claysong's own are made at the start)
        let owner = name.rsplit_once(':').map_or("", |(o, _)| o);
        if owner != who.as_str() {
            return Err(ApiError::argument(format!(
                "registry \"{name}\": no such registry ({owner} has not made it: a mod's registry exists once that mod \
                 adds to it or watches it)"
            )));
        }
        if t.registries.iter().filter(|r| r.owner.as_ref() == Some(who)).count() >= REGS_A_MOD {
            return Err(ApiError::limit(format!("registry \"{name}\": a mod may create {REGS_A_MOD} registries")));
        }
        if t.registries.len() >= REGISTRIES {
            return Err(ApiError::limit(format!("registry \"{name}\": there may be {REGISTRIES} registries in all")));
        }
        t.registries.push(Registry::new(name, Some(who.clone())));
        Ok(t.registries.len() - 1)
    }

    /// `regAdd(name, entry)`: an entry of the mod's added: its number.
    pub fn together_reg_add(&self, cx: &mut CallCx<'_>, name: &str, entry: &Value) -> ApiResult<Value> {
        let main = in_mod(cx, "registry()")?;
        if !registry_ok(name) {
            return Err(ApiError::argument(format!("\"{name}\" is not a registry's name")));
        }
        let json = crossing(entry)
            .map_err(|why| ApiError::argument(format!("registry \"{name}\" add(): {why} (an entry is a value)")))?;
        let len = json.as_str().len();
        if len > ENTRY_BYTES {
            return Err(ApiError::limit(format!(
                "registry \"{name}\" add(): an entry is at most {ENTRY_BYTES} bytes as JSON"
            )));
        }
        let me = cx.mod_id.clone();
        let (i, n) = {
            let mut t = self.together.borrow_mut();
            let all: usize = t
                .registries
                .iter()
                .flat_map(|r| &r.entries)
                .filter(|e| e.owner == me)
                .map(|e| e.json.as_str().len())
                .sum::<usize>()
                + len;
            if all > REG_BYTES {
                return Err(ApiError::limit(format!(
                    "registry \"{name}\" add(): a mod's entries are at most {REG_BYTES} bytes in all"
                )));
            }
            let i = Self::registry_for(&mut t, &me, name)?;
            let r = &mut t.registries[i];
            if r.entries.iter().filter(|e| e.owner == me).count() >= REG_ENTRIES {
                return Err(ApiError::limit(format!("a mod may have {REG_ENTRIES} entries in one registry")));
            }
            r.next_n += 1;
            (i, r.next_n)
        };
        let (who, reg) = (me.clone(), name.to_owned());
        let key = self.live_add(main, &me, format!("an entry of the registry {name}"), move |s, _| {
            s.together.borrow_mut().entry_gone(&reg, &who, n);
        });
        let raw = self.raw_data(&me);
        let mut t = self.together.borrow_mut();
        let r = &mut t.registries[i];
        r.entries.push(Entry { owner: me, n, json, raw, key });
        r.dirty = true;
        Ok(Value::Int(i64::from(n)))
    }

    /// `regRemove(name, n)`: the mod's entry `n` taken out (nothing when it has none of that number).
    pub fn together_reg_remove(&self, cx: &mut CallCx<'_>, name: &str, n: u32) -> ApiResult<Value> {
        in_mod(cx, "registry()")?;
        let key = {
            let mut t = self.together.borrow_mut();
            let Some(i) = t.registry(name) else { return Ok(Value::Null) };
            let r = &mut t.registries[i];
            let Some(at) = r.entries.iter().position(|e| e.n == n && &e.owner == cx.mod_id) else {
                return Ok(Value::Null);
            };
            r.dirty = true;
            r.entries.remove(at).key
        };
        self.live_end(key);
        Ok(Value::Null)
    }

    /// `regList(name)`: `[{mod, entry}]` in load order, then the order added (none of a raw mod's for a mod that holds
    /// the network).
    pub fn together_reg_list(&self, cx: &mut CallCx<'_>, name: &str) -> ApiResult<Value> {
        in_mod(cx, "registry()")?;
        let net = self.has_net(cx.mod_id);
        let order = self.load_order.borrow();
        let place = |id: &ModId| order.iter().position(|o| o == id).unwrap_or(usize::MAX);
        let t = self.together.borrow();
        let Some(i) = t.registry(name) else { return Ok(Value::List(Vec::new())) };
        let mut entries: Vec<&Entry> = t.registries[i].entries.iter().filter(|e| !(e.raw && net)).collect();
        entries.sort_by_key(|e| (place(&e.owner), e.n));
        Ok(Value::List(
            entries
                .into_iter()
                .map(|e| {
                    Value::Record(vec![
                        ("mod".into(), Value::String(e.owner.to_string())),
                        ("entry".into(), Value::Json(e.json.clone())),
                    ])
                })
                .collect(),
        ))
    }

    /// A registry's entries as the engine reads them (`shared.rs`, Claysong's own registries): each mod's, in load
    /// order, then the order added, with its number.
    pub(crate) fn registry_entries(&self, name: &str) -> Vec<(ModId, u32, Json)> {
        let order = self.load_order.borrow();
        let place = |id: &ModId| order.iter().position(|o| o == id).unwrap_or(usize::MAX);
        let t = self.together.borrow();
        let Some(i) = t.registry(name) else { return Vec::new() };
        let mut entries: Vec<&Entry> = t.registries[i].entries.iter().collect();
        entries.sort_by_key(|e| (place(&e.owner), e.n));
        entries.into_iter().map(|e| (e.owner.clone(), e.n, e.json.clone())).collect()
    }

    /// `regWatch(name, on)`: the mod told (or no longer) when the registry changes, at the step.
    pub fn together_reg_watch(&self, cx: &mut CallCx<'_>, name: &str, on: bool) -> ApiResult<Value> {
        let main = in_mod(cx, "registry()")?;
        if !registry_ok(name) {
            if on {
                return Err(ApiError::argument(format!("\"{name}\" is not a registry's name")));
            }
            return Ok(Value::Null);
        }
        let me = cx.mod_id.clone();
        if on {
            {
                let mut t = self.together.borrow_mut();
                let i = Self::registry_for(&mut t, &me, name)?;
                if t.registries[i].watchers.iter().any(|(w, _)| w == &me) {
                    return Ok(Value::Null);
                }
            }
            let (who, reg) = (me.clone(), name.to_owned());
            let key = self.live_add(main, &me, format!("watches the registry {name}"), move |s, _| {
                s.together.borrow_mut().watch_gone(&reg, &who);
            });
            let mut t = self.together.borrow_mut();
            if let Some(i) = t.registry(name) {
                t.registries[i].watchers.push((me, key));
            }
        } else {
            let key = {
                let mut t = self.together.borrow_mut();
                t.registry(name).and_then(|i| {
                    let w = &mut t.registries[i].watchers;
                    w.iter().position(|(m, _)| m == &me).map(|at| w.remove(at).1)
                })
            };
            if let Some(k) = key {
                self.live_end(k);
            }
        }
        Ok(Value::Null)
    }

    /// An export's pending promise settled (its reactions, in the callee's runtime): the answer queued for its caller
    /// while the call is still awaited (`charge`: the caller's heap paying for it).
    pub fn together_answer(&self, key: u64, result: Result<Json, ApiError>, charge: Option<HeapCharge>) {
        let mut t = self.together.borrow_mut();
        let Some(a) = t.awaiting.remove(&key) else { return };
        let raw = self.raw_data(&a.callee);
        t.queue.push_back(Queued::Answer {
            caller: a.caller,
            callee: a.callee,
            name: a.name,
            promise: a.promise,
            result,
            raw,
            charge,
        });
    }

    // ---- the step

    /// The together step (after the game's events, before the UI's flushes and the writes): the commands the player
    /// ran from the palette (`shared.rs`), the network's events,
    /// the workers' messages, then at most [`ROUNDS`] rounds while anything waits, each delivering the emits in
    /// order, telling the watchers of each registry that changed, and running the queue.
    pub fn together_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        self.commands_deliver(main, scripts);
        self.net_step(main, scripts);
        scripts.workers(main, self);
        for _ in 0..ROUNDS {
            let (emits, dirty, batch) = {
                let t = self.together.get_mut();
                if t.emits.is_empty() && t.queue.is_empty() && !t.registries.iter().any(|r| r.dirty) {
                    break;
                }
                let dirty: Vec<String> = t
                    .registries
                    .iter_mut()
                    .filter(|r| r.dirty)
                    .map(|r| {
                        r.dirty = false;
                        r.name.clone()
                    })
                    .collect();
                (std::mem::take(&mut t.emits), dirty, std::mem::take(&mut t.queue))
            };
            for e in emits {
                self.deliver_emit(main, scripts, &e);
            }
            for name in dirty {
                let mods = Rc::clone(&self.load_order.borrow());
                for m in mods.iter() {
                    let watches = {
                        let t = self.together.get_mut();
                        t.registry(&name).is_some_and(|i| t.registries[i].watchers.iter().any(|(w, _)| w == m))
                    };
                    if watches && self.runs(m) {
                        scripts.deliver(main, self, m, "registry", &[Value::String(name.clone())]);
                    }
                }
            }
            for q in batch {
                let ran = match q {
                    q @ Queued::Call { .. } => self.run_call(main, scripts, q),
                    q @ Queued::Answer { .. } => self.run_answer(main, scripts, q),
                    Queued::Load { caller, callee, promise } => {
                        self.run_load(main, scripts, &caller, &callee, promise);
                        Ran::Done
                    }
                };
                if let Ran::Wait(q) = ran {
                    self.together.get_mut().later.push_back(q);
                }
            }
        }
        // (first in the next frame's step, in their order)
        let t = self.together.get_mut();
        while let Some(q) = t.later.pop_back() {
            t.queue.push_front(q);
        }
    }

    fn deliver_emit(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost, e: &Emit) {
        let mods = Rc::clone(&self.load_order.borrow());
        for m in mods.iter() {
            if !self.runs(m) || !self.together.get_mut().listens(m, &e.name) {
                continue;
            }
            if e.raw && self.has_net(m) {
                continue; // (spec 12.5: not delivered)
            }
            let t0 = host_sys::time::thread_user_ns();
            let args = [Value::String(e.name.clone()), Value::Json(e.data.clone()), Value::String(e.from.to_string())];
            scripts.deliver(main, self, m, "event", &args);
            // (copying it to each listener is the emitter's cost)
            scripts.charge_ns(&e.from, host_sys::time::thread_user_ns() - t0);
        }
    }

    fn run_call(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost, q: Queued) -> Ran {
        let Queued::Call { caller, callee, name, args, promise, raw, charge } = q else { return Ran::Done };
        if !self.runs(&caller) {
            return Ran::Done; // (the caller has gone: no one waits)
        }
        let budget_ns = scripts.caller_left_ns(&caller);
        if budget_ns <= 0 {
            return Ran::Wait(Queued::Call { caller, callee, name, args, promise, raw, charge });
        }
        drop(charge); // (the arguments are the callee's now)
        let answer = |s: &mut Services, result: Result<Json, ApiError>| {
            let raw = s.raw_data(&callee);
            s.together.get_mut().queue.push_back(Queued::Answer {
                caller: caller.clone(),
                callee: callee.clone(),
                name: name.clone(),
                promise,
                result,
                raw,
                charge: None,
            });
        };
        if !self.runs(&callee) {
            let e = ApiError::mod_call(
                callee.as_str(),
                "not-running",
                format!("{callee} is not running (not installed, off, failed or stopped)"),
            );
            answer(self, Err(e));
            return Ran::Done;
        }
        if raw && self.has_net(&callee) {
            let e = ApiError::mod_call(
                callee.as_str(),
                "refused",
                format!(
                    "{caller} holds raw game data and {callee} the network: no value crosses between them (spec 12.5)"
                ),
            );
            answer(self, Err(e));
            return Ran::Done;
        }
        let key = self.together.get_mut().key();
        let call = ExportCall { caller: &caller, callee: &callee, name: &name, args: &args, key, budget_ns };
        match scripts.export_call(main, self, &call) {
            ExportOutcome::Answered(Ok(json)) => {
                let charge = scripts.heap_charge(&caller, json.as_str().len() + QUEUED_OVERHEAD);
                if charge.is_none() {
                    let e = ApiError::mod_call(
                        callee.as_str(),
                        "value",
                        format!("{callee}'s {name} answered with more than the caller's heap has room for"),
                    );
                    answer(self, Err(e));
                } else {
                    let raw = self.raw_data(&callee);
                    self.together.get_mut().queue.push_back(Queued::Answer {
                        caller: caller.clone(),
                        callee: callee.clone(),
                        name: name.clone(),
                        promise,
                        result: Ok(json),
                        raw,
                        charge,
                    });
                }
            }
            ExportOutcome::Answered(Err(e)) => answer(self, Err(e)),
            ExportOutcome::Pending => {
                self.together.get_mut().awaiting.insert(
                    key,
                    Awaiting { caller: caller.clone(), callee: callee.clone(), name: name.clone(), promise },
                );
            }
            ExportOutcome::NotRunning => {
                let e = ApiError::mod_call(callee.as_str(), "not-running", format!("{callee} is not running"));
                answer(self, Err(e));
            }
        }
        Ran::Done
    }

    fn run_answer(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost, q: Queued) -> Ran {
        let Queued::Answer { caller, callee, name, promise, result, raw, charge } = q else { return Ran::Done };
        if !self.runs(&caller) {
            return Ran::Done;
        }
        if scripts.caller_left_ns(&caller) <= 0 {
            return Ran::Wait(Queued::Answer { caller, callee, name, promise, result, raw, charge });
        }
        let result = if raw && self.has_net(&caller) {
            // (an answer or an error: nothing of the callee's crosses, its text and fields dropped)
            Err(ApiError::mod_call(
                callee.as_str(),
                "refused",
                "the answer came from a mod with raw game data, and this mod holds the network: nothing of it crosses \
                 (spec 12.5)",
            ))
        } else {
            result
        };
        drop(charge);
        scripts.settle_now(main, self, &caller, promise, result.map(Value::Json));
        Ran::Done
    }

    fn run_load(
        &mut self,
        main: &MainThread,
        scripts: &mut dyn ScriptHost,
        caller: &ModId,
        callee: &ModId,
        promise: u64,
    ) {
        if !self.runs(caller) {
            return;
        }
        let names = if self.runs(callee) { self.linked(callee.as_str()).map(|m| m.exports.clone()) } else { None };
        let v = names.map_or(Value::Null, |n| Value::List(n.into_iter().map(Value::String).collect()));
        scripts.settle_now(main, self, caller, promise, Ok(v));
    }

    /// A mod stopped: what is queued of it dropped (its charges with it), calls to it and answers it owed answered
    /// `not-running`, its part gone. Its registrations went with its journal's undo; a registry it made stays.
    pub(crate) fn together_gone(&mut self, id: &ModId) {
        let t = self.together.get_mut();
        let mut keep = VecDeque::new();
        let mut owed = Vec::new();
        for q in t.queue.drain(..).chain(t.later.drain(..)) {
            match q {
                Queued::Call { caller, .. } | Queued::Answer { caller, .. } | Queued::Load { caller, .. }
                    if &caller == id => {}
                Queued::Call { caller, callee, name, promise, .. } if &callee == id => {
                    owed.push(TogetherService::not_running_answer(
                        caller,
                        callee,
                        name,
                        promise,
                        "stopped before it answered",
                    ));
                }
                q => keep.push_back(q),
            }
        }
        t.queue = keep;
        let gone: Vec<u64> =
            t.awaiting.iter().filter(|(_, a)| &a.callee == id || &a.caller == id).map(|(k, _)| *k).collect();
        for k in gone {
            if let Some(a) = t.awaiting.remove(&k)
                && &a.caller != id
            {
                owed.push(TogetherService::not_running_answer(
                    a.caller,
                    a.callee,
                    a.name,
                    a.promise,
                    "stopped before it answered",
                ));
            }
        }
        t.queue.extend(owed);
        t.emits.retain(|e| &e.from != id);
        t.mods.remove(id);
        // (its entries and watches went with its journal; anything left of it goes now)
        for r in &mut t.registries {
            let before = r.entries.len();
            r.entries.retain(|e| &e.owner != id);
            r.dirty |= r.entries.len() != before;
            r.watchers.retain(|(w, _)| w != id);
        }
    }
}

/// The main thread's token of a call from the mod's own runtime: a worker's (or the content module's) is refused.
fn in_mod<'a>(cx: &CallCx<'a>, what: &str) -> ApiResult<&'a MainThread> {
    if cx.context != Context::Mod {
        return Err(ApiError::new(ErrorClass::Context, format!("claysong/mods {what}: a worker has no mods API")));
    }
    cx.main()
}

#[cfg(test)]
pub(crate) mod tests;
