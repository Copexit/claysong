//! `claysong/content` (content.c, content_read.c): the content stage's declarations, the names they gave, and
//! `content.read`, the game's data as the mods left it.
//!
//! **The stage.** A mod's content module runs once while the game starts, before the game opens its first file: the
//! loader drives it at `game_init` (`crate::loader::Loader::content_stage`, on services of the stage's own):
//! [`Services::content_begin`], the module run in the content context, [`Services::content_end`] (or
//! [`Services::content_abort`] when it fails). Its calls declare what the mod adds into a `content::plan::Content`; the
//! loader makes the outputs from it, and a later start with the same files takes the plan from the cache instead of
//! running the module ([`Services::content_added`]). Every mod's declarations are given to the runtime's services at
//! the first acquire phase (`Loader::start`, [`Services::content_added`]) and kept for the session, so
//! `items.grant("owner/name:id")`, `actors.list` and the others resolve a mod's own names
//! ([`Services::content_resolve`]), `claysong/behaviour` finds the components a new actor's scripts name
//! ([`Services::content_scripts`]), and the stage's declarations are features (`has()`) from then on. A saved flag is
//! declared only by a mod that holds `save.flags` (`allow_saved`).
//!
//! **Reads.** A call checks its names and queues the read; the reader thread ("lsmod-read", made at the first call)
//! reads through the host's [`ContentReader`] and settles the Promise, which the script sees at a later frame. At most
//! [`READ_QUEUE`] reads wait, every mod's together. A read whose answer the reader makes in parts (a map's placements)
//! settles in parts ([`PartSink`]): the thread waits while more than [`PART_WAIT_BYTES`] wait to be handed to the mods
//! (woken by each settle that took answers), and stops a read whose promise was let go.

use std::collections::BTreeMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::bindings::{ContentApi, ContentReadApi, PlacementsOptions, ReadTextOptions, resolve};
use crate::call::{CallCx, ModId, Promise, Settlements};
use crate::error::{ApiError, ApiResult};
use crate::value::Json;

use super::Services;
use super::host::{ContentReader, PART_WAIT_BYTES, PartSink, PartStop, ReadJob};

/// Reads waiting, every mod's together.
pub const READ_QUEUE: usize = 64;
/// A row's key or a label, at most.
pub const LABEL_MAX: usize = 256;

/// A read for the reader thread: the job, its promise and what settles the promise with the answer.
type ReadRequest = (ReadJob, Promise, fn(Promise, Json));

/// The content service's state: the running stage's declarations, every mod's kept, the reader's queue.
#[derive(Default)]
pub(crate) struct ContentService {
    running: Option<(ModId, content::plan::Content)>,
    added: BTreeMap<ModId, content::plan::Content>,
    reader: Option<Sender<ReadRequest>>,
    waiting: Arc<Mutex<usize>>,
}

/// What the reader thread waits on while it sends parts: the promises let go, and a settle's wake.
#[derive(Default)]
struct PartGate {
    gone: Mutex<Vec<u64>>,
    wake: Condvar,
}

/// The promises let go that the gate remembers, at most (a read looks for its own while it runs).
const GONE_KEPT: usize = 1024;

impl PartGate {
    /// The gate told by `settlements` (its hooks set once a queue).
    fn hook(self: &Arc<Self>, settlements: &Arc<Settlements>, hooked: &mut Option<Arc<Settlements>>) {
        if hooked.as_ref().is_some_and(|h| Arc::ptr_eq(h, settlements)) {
            return;
        }
        let (on_gone, on_taken) = (Arc::clone(self), Arc::clone(self));
        settlements.set_hooks(
            Box::new(move |id| {
                let mut g = on_gone.gone.lock().unwrap_or_else(PoisonError::into_inner);
                if g.len() >= GONE_KEPT {
                    g.remove(0);
                }
                g.push(id);
                on_gone.wake.notify_all();
            }),
            Box::new(move || on_taken.wake.notify_all()),
        );
        *hooked = Some(Arc::clone(settlements));
    }

    /// A read over: its promise no longer looked for.
    fn done(&self, id: u64) {
        self.gone.lock().unwrap_or_else(PoisonError::into_inner).retain(|g| *g != id);
    }
}

/// A promise's answer in parts, as the reader sends them.
struct PromiseParts<'a> {
    promise: &'a Promise,
    gate: &'a PartGate,
}

impl PartSink for PromiseParts<'_> {
    fn part(&mut self, json: &str, last: bool) -> Result<(), PartStop> {
        let id = self.promise.id();
        let settlements = self.promise.settlements();
        let mut gone = self.gate.gone.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if gone.contains(&id) {
                return Err(PartStop::Gone);
            }
            if settlements.pending_bytes() <= PART_WAIT_BYTES {
                break;
            }
            // (woken by a settle that took answers; the timeout only bounds a missed wake)
            gone = match self.gate.wake.wait_timeout(gone, Duration::from_millis(100)) {
                Ok((g, _)) => g,
                Err(p) => p.into_inner().0,
            };
        }
        drop(gone);
        let j = Json::parse(json)
            .map_err(|e| PartStop::Refused(format!("content.read: a part of the answer is no value: {}", e.message)))?;
        self.promise.part(j, last);
        Ok(())
    }
}

/// One read on the reader thread: in parts when the reader makes it so, else whole.
fn read_one(reader: &dyn ContentReader, gate: &PartGate, job: &ReadJob, promise: Promise, settle: fn(Promise, Json)) {
    let parted = reader.read_parts(job, &mut PromiseParts { promise: &promise, gate });
    gate.done(promise.id());
    match parted {
        Some(Ok(true)) => {}
        Some(Ok(false)) => settle(promise, Json::null()),
        Some(Err((class, why))) => promise.reject(ApiError::new(class, why)),
        None => match reader.read(job) {
            Ok(Some(text)) => match Json::parse(&text) {
                Ok(j) => settle(promise, j),
                Err(e) => {
                    promise.reject(ApiError::host(format!("content.read: the answer is no value: {}", e.message)))
                }
            },
            Ok(None) => settle(promise, Json::null()),
            Err((class, why)) => promise.reject(ApiError::new(class, why)),
        },
    }
}

fn word_ok(s: &str, max: usize, underscore: bool) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|c| c.is_ascii_alphanumeric() || (underscore && c == b'_'))
}

impl Services {
    /// The content stage of a mod begins: its module's declarations are kept until [`Services::content_end`].
    /// `allow_saved`: the mod holds `save.flags` (saved flags may be declared).
    pub fn content_begin(&self, id: &ModId, default_language: &str, allow_saved: bool) {
        let mut c = content::plan::Content::new(id.as_str(), default_language);
        c.allow_saved(allow_saved);
        self.content.borrow_mut().running = Some((id.clone(), c));
    }

    /// Whether a content stage has begun this session (one runs now, or one ended): the stage's declarations are
    /// features from then on.
    #[must_use]
    pub fn content_staged(&self) -> bool {
        let s = self.content.borrow();
        s.running.is_some() || !s.added.is_empty()
    }

    /// The stage of the running mod ends: its declarations, for the loader to make the outputs of (they are kept for
    /// the session's names too).
    pub fn content_end(&self) -> Option<content::plan::Content> {
        let mut s = self.content.borrow_mut();
        let (id, c) = s.running.take()?;
        s.added.insert(id, c.clone());
        Some(c)
    }

    /// A mod's declarations kept for the session's names (one whose plan came from the cache, its module not run; and
    /// at the first acquire phase, every stage's for the runtime's services).
    pub fn content_added(&self, id: &ModId, c: content::plan::Content) {
        self.content.borrow_mut().added.insert(id.clone(), c);
    }

    /// The game's hashes of the running mods' content flags bound to `to` (`content.flag`'s `bind`, such as
    /// `"clayflute.sung"`), by mod id, each mod's in its declarations' order.
    pub(crate) fn content_binds(&self, to: &str) -> Vec<u32> {
        let s = self.content.borrow();
        let running = self.running.borrow();
        s.added
            .iter()
            .filter(|(id, _)| running.contains_key(*id))
            .flat_map(|(_, c)| c.binds().filter(|(_, b)| *b == to).map(|(name, _)| super::game::flag_hash(name)))
            .collect()
    }

    /// The running stage ends with nothing kept: its module failed.
    pub fn content_abort(&self) {
        self.content.borrow_mut().running = None;
    }

    /// A mod's declarations let go: its outputs could not be made, so nothing of its content is in the game.
    pub fn content_forget(&self, id: &ModId) {
        self.content.borrow_mut().added.remove(id);
    }

    /// The `[type, component]` pairs of a mod's content declarations (content.actor's `scripts`): each new actor's
    /// game name and a scripted component it names, in the declarations' order (`claysong/behaviour`'s `attached()`).
    #[must_use]
    pub fn content_scripts(&self, id: &ModId) -> Vec<(String, String)> {
        let s = self.content.borrow();
        let Some(c) = s.added.get(id) else { return Vec::new() };
        let mut out = Vec::new();
        for (i, e) in c.entries().enumerate() {
            for k in 0.. {
                let Some(script) = c.script(i, k) else { break };
                out.push((e.name.to_owned(), script.to_owned()));
            }
        }
        out
    }

    /// A mod's own item or actor by its id (`"owner/name:id"`, `":id"` the caller's own): its game name.
    #[must_use]
    pub fn content_resolve(&self, caller: &ModId, reference: &str) -> Option<String> {
        let (owner, id) = reference.split_once(':')?;
        if id.is_empty() {
            return None;
        }
        let owner = if owner.is_empty() { caller.clone() } else { ModId::new(owner) };
        let s = self.content.borrow();
        let c = s.added.get(&owner)?;
        c.entries()
            .find(|e| matches!(e.kind, content::plan::Kind::Item | content::plan::Kind::Actor) && e.id == id)
            .map(|e| e.name.to_owned())
    }

    fn declare(&self, kind: &str, def: &str) -> ApiResult<String> {
        let mut s = self.content.borrow_mut();
        let Some((_, c)) = s.running.as_mut() else {
            return Err(ApiError::context(format!("content.{kind}(): the content stage is over")));
        };
        c.declare(kind, def.as_bytes()).map_err(|e| ApiError::argument(format!("content.{kind}(): {e}")))
    }

    fn read_enqueue(&self, job: ReadJob, promise: Promise, settle: fn(Promise, Json)) -> ApiResult<()> {
        let Some(reader) = self.hosts().reader else {
            return Err(ApiError::not_available("content.read (no reader of the game's data in this build)"));
        };
        let mut s = self.content.borrow_mut();
        {
            let mut w = s.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *w >= READ_QUEUE {
                return Err(ApiError::limit(format!(
                    "{READ_QUEUE} reads wait already, every mod's together: ask again at a later frame"
                )));
            }
            *w += 1;
        }
        if s.reader.is_none() {
            let (tx, rx) = channel::<(ReadJob, Promise, fn(Promise, Json))>();
            let waiting = Arc::clone(&s.waiting);
            let made = std::thread::Builder::new().name("lsmod-read".into()).stack_size(1 << 20).spawn(move || {
                let gate = Arc::new(PartGate::default());
                let mut hooked = None;
                for (job, promise, settle) in rx {
                    gate.hook(promise.settlements(), &mut hooked);
                    read_one(reader.as_ref(), &gate, &job, promise, settle);
                    let mut w = waiting.lock().unwrap_or_else(PoisonError::into_inner);
                    *w = w.saturating_sub(1);
                }
            });
            if made.is_err() {
                return Err(ApiError::host("the reader thread could not be started"));
            }
            s.reader = Some(tx);
        }
        if let Some(tx) = &s.reader
            && let Err(e) = tx.send((job, promise, settle))
        {
            (e.0).1.reject(ApiError::host("the reader thread is gone"));
        }
        Ok(())
    }

    fn named(&self, cx: &CallCx<'_>, s: &str) -> String {
        if s.contains(':') { self.content_resolve(cx.mod_id, s).unwrap_or_else(|| s.to_owned()) } else { s.to_owned() }
    }
}

fn language(o: &ReadTextOptions) -> ApiResult<Option<String>> {
    match &o.language {
        None => Ok(None),
        Some(l) => content::read::archive_code(l).map(|c| Some(c.to_owned())).ok_or_else(|| {
            ApiError::argument(format!(
                "no text archive of the language {:?} in this game (an archive's code such as USen, or a language such as en-GB)",
                l.chars().take(40).collect::<String>()
            ))
        }),
    }
}

fn label_ok(what: &str, s: &str) -> ApiResult<()> {
    if s.is_empty() || s.len() > LABEL_MAX || s.contains('\0') {
        return Err(ApiError::argument(format!("{what} is 1 to {LABEL_MAX} bytes of text")));
    }
    Ok(())
}

impl ContentApi for Services {
    fn item(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("item", def.as_str())
    }
    fn actor(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("actor", def.as_str())
    }
    fn model(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("model", def.as_str())
    }
    fn model_of(&self, _cx: &mut CallCx<'_>, actor_or_model: &str) -> ApiResult<String> {
        // (a name of more than 63 bytes, or a character a name has not, is refused as one by the declaration)
        let name: String =
            actor_or_model.chars().take(64).map(|c| if c == '"' || c == '\\' || c < ' ' { '?' } else { c }).collect();
        let def = serde_json::json!({ "of": name }).to_string();
        self.declare("modelOf", &def)
    }
    fn place(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("place", def.as_str())
    }
    fn change(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("change", def.as_str())
    }
    fn change_actor(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("changeActor", def.as_str())
    }
    fn text(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("text", def.as_str())
    }
    fn flag(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("flag", def.as_str())
    }
    fn tree(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("tree", def.as_str())
    }
    fn messages(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("messages", def.as_str())
    }
    fn sound(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("sound", def.as_str())
    }
    fn path(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("path", def.as_str())
    }
    fn patrol(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("patrol", def.as_str())
    }
    fn schedule(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<String> {
        self.declare("schedule", def.as_str())
    }
    fn patch(&self, _cx: &mut CallCx<'_>, def: &Json) -> ApiResult<()> {
        self.declare("patch", def.as_str()).map(|_| ())
    }
}

impl ContentReadApi for Services {
    fn row(&self, cx: &mut CallCx<'_>, table: &str, key: &str, promise: Promise) -> ApiResult<()> {
        if !word_ok(table, 64, false) {
            return Err(ApiError::argument("a table's name is 1 to 64 letters and digits, as ActorInfo"));
        }
        label_ok("a row's key", key)?;
        let key = self.named(cx, key);
        self.read_enqueue(ReadJob::Row { table: table.to_owned(), key }, promise, resolve::content_read_row)
    }

    fn text(
        &self,
        _cx: &mut CallCx<'_>,
        file: &str,
        label: &str,
        options: &ReadTextOptions,
        promise: Promise,
    ) -> ApiResult<()> {
        let ok = !file.is_empty()
            && file.len() <= 128
            && file.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-./".contains(&c));
        if !ok {
            return Err(ApiError::argument(
                "a message file is its path in the text archive, as ActorMsg/Enemy.msbt (letters, digits, _ - . and /)",
            ));
        }
        label_ok("a label", label)?;
        let job = ReadJob::Text {
            language: language(options)?,
            file: file.to_owned(),
            label: label.to_owned(),
            tags: options.tags == Some(true),
        };
        self.read_enqueue(job, promise, resolve::content_read_text)
    }

    fn actor_name(
        &self,
        cx: &mut CallCx<'_>,
        actor: &str,
        options: &ReadTextOptions,
        promise: Promise,
    ) -> ApiResult<()> {
        let actor = self.named(cx, actor);
        if actor.is_empty() || actor.len() > 63 || actor.contains('\0') {
            return Err(ApiError::argument("an actor's name is 1 to 63 bytes, as Enemy_Octorok"));
        }
        let job = ReadJob::ActorName { language: language(options)?, actor, tags: options.tags == Some(true) };
        self.read_enqueue(job, promise, resolve::content_read_actor_name)
    }

    fn map_name(&self, _cx: &mut CallCx<'_>, map: &str, options: &ReadTextOptions, promise: Promise) -> ApiResult<()> {
        if !word_ok(map, 63, true) {
            return Err(ApiError::argument(
                "a map's name is 1 to 63 letters, digits and _, as state().map names it: ForestFolkForest_Child",
            ));
        }
        let job =
            ReadJob::MapName { language: language(options)?, map: map.to_owned(), tags: options.tags == Some(true) };
        self.read_enqueue(job, promise, resolve::content_read_map_name)
    }

    fn component(&self, cx: &mut CallCx<'_>, actor: &str, name: &str, promise: Promise) -> ApiResult<()> {
        let actor = self.named(cx, actor);
        if !word_ok(&actor, 63, true) {
            return Err(ApiError::argument("an actor's name is 1 to 63 letters, digits and _, as Enemy_Octorok"));
        }
        if !word_ok(name, 71, false) {
            return Err(ApiError::argument("a component is named by its reference, letters and digits: Life, DropRef"));
        }
        self.read_enqueue(ReadJob::Component { actor, name: name.to_owned() }, promise, resolve::content_read_component)
    }

    fn placements(
        &self,
        _cx: &mut CallCx<'_>,
        map: &str,
        options: &PlacementsOptions,
        promise: Promise,
    ) -> ApiResult<()> {
        if !word_ok(map, 63, true) {
            return Err(ApiError::argument(
                "a map's name is 1 to 63 letters, digits and _, as state().map names it: ForestFolkForest_Child",
            ));
        }
        if options.param.as_deref().is_some_and(|p| !word_ok(p, 64, true)) {
            return Err(ApiError::argument("a parameter's key is 1 to 64 letters, digits and _, as Drop__DropActor"));
        }
        if options.actor.as_deref().is_some_and(|a| !word_ok(a, 63, true)) {
            return Err(ApiError::argument("an actor's name is 1 to 63 letters, digits and _, as Obj_TreasureBox"));
        }
        let job =
            ReadJob::Placements { map: map.to_owned(), param: options.param.clone(), actor: options.actor.clone() };
        self.read_enqueue(job, promise, resolve::content_read_placements)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_words() {
        assert!(word_ok("ActorInfo", 64, false));
        assert!(!word_ok("Actor_Info", 64, false));
        assert!(word_ok("ForestFolkForest_Child", 63, true));
        assert!(!word_ok("", 63, true));
    }
}
