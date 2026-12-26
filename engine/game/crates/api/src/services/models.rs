//! `claysong/gfx`'s `model`: a mod's glTF models, read off the game's thread for the world layer to draw
//! (`gfx.world.model`, [`super::gfx`]; the spec's 10.1).
//!
//! `model(path)` checks the path (as `claysong/files` does), makes the mod a [`Model`](crate::bindings::HandleType)
//! handle at once and hands the read to the models' reader thread: the file and the files it names (its `.bin`,
//! its images: beside it in the mod's folder, never through a symlink or out of it) are read and checked by
//! [`content::assets::gltf::read`], and the Promise settles with the handle once the model is held, or is rejected
//! saying why. The mod sees the handle only then: a model a script holds is always read.
//!
//! What a mod's models hold once read is charged to it while anything holds them (its handle, a world shape that draws
//! it, a list the renderer may still read): at most [`MODELS_BYTES`] a mod, and at most [`MODELS_LOADING`] reads
//! waiting. A failed read's handle is let go at the frame's end.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use content::assets::gltf;
use game_sites::MainThread;

use crate::bindings::{HandleType, ModelApi, ModelInfo, Vec3, resolve};
use crate::call::{CallCx, ModId, Promise};
use crate::disk::{Disk, DiskError};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::LiveKey;
use crate::value::Handle;

use super::Services;
use super::host::WorldMesh;
use super::slots::Slots;

/// What a mod's models hold together once read, at most (the spec's 64 MB of meshes and textures).
pub const MODELS_BYTES: usize = 64 << 20;
/// A mod's model reads waiting at once, at most.
pub const MODELS_LOADING: usize = 4;
/// Models every mod holds together, at most (handles).
pub const MODELS_MAX: usize = 1024;

/// Each mod's charge: the bytes its models hold, its reads waiting.
#[derive(Debug, Default)]
struct Held {
    bytes: usize,
    loading: usize,
}

type Ledger = Arc<Mutex<BTreeMap<ModId, Held>>>;

fn lock(l: &Ledger) -> std::sync::MutexGuard<'_, BTreeMap<ModId, Held>> {
    l.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A model's bytes charged to its mod, given back when the last holder lets it go.
#[derive(Debug)]
pub struct Charge {
    ledger: Ledger,
    owner: ModId,
    bytes: usize,
}

impl Drop for Charge {
    fn drop(&mut self) {
        if let Some(h) = lock(&self.ledger).get_mut(&self.owner) {
            h.bytes = h.bytes.saturating_sub(self.bytes);
        }
    }
}

/// A read's outcome: the model, or a failed read (its handle let go at the frame's end).
type Outcome = Arc<OnceLock<Option<Arc<WorldMesh>>>>;

struct Slot {
    read: Outcome,
    path: String,
    live: LiveKey,
}

struct Job {
    owner: ModId,
    root: PathBuf,
    rel: String,
    handle: Handle,
    read: Outcome,
    promise: Promise,
}

/// The models' state: the handles, the reader thread's queue (made at the first read), the mods' charges.
pub(crate) struct ModelsService {
    slots: Slots<Slot>,
    reader: Option<Sender<Job>>,
    ledger: Ledger,
}

impl Default for ModelsService {
    fn default() -> Self {
        Self { slots: Slots::new(HandleType::Model, MODELS_MAX), reader: None, ledger: Ledger::default() }
    }
}

/// A model's file name: a `.glb` or a `.gltf`.
fn is_model(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.ends_with(".glb") || lower.ends_with(".gltf")
}

/// A URI of the model's (`textures/hat.png`) as a path of the mod's folder, from the model's own folder.
fn beside(model: &str, uri: &str) -> Result<String, String> {
    let dir = model.rsplit_once('/').map_or("", |(d, _)| d);
    let rel = if dir.is_empty() { uri.to_owned() } else { format!("{dir}/{uri}") };
    super::files::path_ok(&rel, false)
        .map_err(|e| format!("not a file beside the model in the mod's folder ({})", e.message))
}

/// The read itself, on the reader thread.
fn run(disk: &dyn Disk, ledger: &Ledger, j: Job) {
    static NEXT_MESH: AtomicU64 = AtomicU64::new(1);
    let fail = |j: Job, e: ApiError| {
        let _ = j.read.set(None);
        j.promise.reject(e);
    };
    let limits = gltf::Limits::default();
    let data = match disk.read_inside(&j.root, &j.rel, limits.file_bytes) {
        Ok(d) => d,
        Err(e) => {
            let class = if matches!(e, DiskError::Missing) { ErrorClass::NotFound } else { ErrorClass::Argument };
            let why = format!("claysong/gfx model(): {}: {e}", j.rel);
            return fail(j, ApiError::new(class, why));
        }
    };
    let mut external = |uri: &str, left: usize| -> Result<Vec<u8>, String> {
        let rel = beside(&j.rel, uri)?;
        disk.read_inside(&j.root, &rel, left).map_err(|e| e.to_string())
    };
    let model = match gltf::read(&data, &mut external, &limits) {
        Ok(m) => m,
        Err(e) => {
            let why = format!("claysong/gfx model(): {}: {e}", j.rel);
            return fail(j, ApiError::argument(why));
        }
    };
    let bytes = model.bytes();
    {
        let mut l = lock(ledger);
        let h = l.entry(j.owner.clone()).or_default();
        if h.bytes + bytes > MODELS_BYTES {
            let why = format!(
                "claysong/gfx model(): {}: {bytes} bytes once read, and the mod's models hold {} of the {MODELS_BYTES} \
                 they may: release one first",
                j.rel, h.bytes
            );
            drop(l);
            return fail(j, ApiError::limit(why));
        }
        h.bytes += bytes;
    }
    let charge = Charge { ledger: Arc::clone(ledger), owner: j.owner.clone(), bytes };
    let id = NEXT_MESH.fetch_add(1, Ordering::Relaxed);
    host_sys::log::info(&format!(
        "mod runtime: {}: model {}: {} ({} triangles, {} vertices, {} textures, {bytes} bytes{})",
        j.owner,
        j.handle.id,
        j.rel,
        model.triangles(),
        model.vertices.len(),
        model.textures.len(),
        if model.skipped > 0 {
            format!("; {} primitives not triangles, left out", model.skipped)
        } else {
            String::new()
        }
    ));
    let mesh = Arc::new(WorldMesh { id, model, charge: Some(charge) });
    // (held before the Promise settles: the script sees the handle only with its model there)
    let _ = j.read.set(Some(mesh));
    resolve::gfx_model(j.promise, j.handle);
}

impl Services {
    /// A model of the mod's, read and held: `None` while it is read, when it failed, or for a stale handle.
    pub(crate) fn model_mesh(&self, id: &ModId, h: Handle) -> ApiResult<Arc<WorldMesh>> {
        let m = self.models.borrow();
        let s = m.slots.get(id, h).ok_or_else(|| ApiError::stale("model"))?;
        match s.read.get() {
            Some(Some(mesh)) => Ok(Arc::clone(mesh)),
            Some(None) => Err(ApiError::argument(format!("the model {} could not be read", s.path))),
            None => Err(ApiError::argument(format!("the model {} is still being read: await gfx.model", s.path))),
        }
    }

    fn model_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        self.models.borrow_mut().slots.remove(id, h).map(|s| s.live)
    }

    /// At the frame's end: the handles of failed reads let go.
    pub(crate) fn models_step(&self) {
        let failed: Vec<(Handle, ModId)> = {
            let m = self.models.borrow();
            m.slots
                .iter()
                .filter(|(_, _, s)| matches!(s.read.get(), Some(None)))
                .map(|(h, o, _)| (h, o.clone()))
                .collect()
        };
        for (h, owner) in failed {
            if let Some(k) = self.model_drop(&owner, h) {
                self.live_end(k);
            }
        }
    }

    /// `gfx.model`: the read handed to the reader thread, the handle made now and settled with the model.
    pub(crate) fn model_load(&self, cx: &CallCx<'_>, path: &str, promise: Promise) -> ApiResult<()> {
        let main: &MainThread = cx.main()?;
        let rel = super::files::path_ok(path, false)?;
        if !is_model(&rel) {
            return Err(ApiError::argument(format!("{rel:.200}: a model is a glTF file, .glb or .gltf")));
        }
        let root = self.mod_root(cx.mod_id).ok_or_else(|| ApiError::context("the mod has no folder"))?;
        let id = cx.mod_id.clone();
        let read = Outcome::default();
        let h = {
            let mut m = self.models.borrow_mut();
            {
                let mut l = lock(&m.ledger);
                let held = l.entry(id.clone()).or_default();
                if held.loading >= MODELS_LOADING {
                    return Err(ApiError::limit(format!(
                        "the mod has {MODELS_LOADING} models being read already: await one first"
                    )));
                }
                held.loading += 1;
            }
            let slot = Slot { read: Arc::clone(&read), path: rel.clone(), live: LiveKey::default() };
            match m.slots.insert(&id, slot) {
                Some(h) => h,
                None => {
                    if let Some(held) = lock(&m.ledger).get_mut(&id) {
                        held.loading = held.loading.saturating_sub(1);
                    }
                    return Err(ApiError::limit("the mods' models are full: release one first"));
                }
            }
        };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("a model ({rel})"), move |s, _| {
            s.model_drop(&owner, h);
        });
        let mut m = self.models.borrow_mut();
        if let Some(s) = m.slots.get_mut(&id, h) {
            s.live = live;
        }
        if m.reader.is_none() {
            let (tx, rx) = channel::<Job>();
            let disk = Arc::clone(&self.disk);
            let ledger = Arc::clone(&m.ledger);
            let made = std::thread::Builder::new().name("lsmod-models".into()).spawn(move || {
                for j in rx {
                    let owner = j.owner.clone();
                    run(disk.as_ref(), &ledger, j);
                    if let Some(h) = lock(&ledger).get_mut(&owner) {
                        h.loading = h.loading.saturating_sub(1);
                    }
                }
            });
            if made.is_err() {
                let _ = read.set(None);
                if let Some(held) = lock(&m.ledger).get_mut(&id) {
                    held.loading = held.loading.saturating_sub(1);
                }
                return Err(ApiError::host("the models' reader thread could not be made"));
            }
            m.reader = Some(tx);
        }
        let job = Job { owner: id, root, rel, handle: h, read, promise };
        if let Some(tx) = &m.reader
            && let Err(e) = tx.send(job)
        {
            if let Some(held) = lock(&m.ledger).get_mut(&e.0.owner) {
                held.loading = held.loading.saturating_sub(1);
            }
            let _ = e.0.read.set(None);
            e.0.promise.reject(ApiError::host("the models' reader thread is gone"));
        }
        Ok(())
    }
}

impl ModelApi for Services {
    fn info(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<ModelInfo> {
        let mesh = self.model_mesh(cx.mod_id, this)?;
        let m = &mesh.model;
        let v = |p: [f32; 3]| Vec3 { x: f64::from(p[0]), y: f64::from(p[1]), z: f64::from(p[2]) };
        let n = |x: usize| i64::try_from(x).unwrap_or(i64::MAX);
        Ok(ModelInfo {
            triangles: n(m.triangles()),
            vertices: n(m.vertices.len()),
            textures: n(m.textures.len()),
            bytes: n(m.bytes()),
            min: v(m.min),
            max: v(m.max),
        })
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        if let Some(k) = self.model_drop(cx.mod_id, this) {
            self.live_end(k);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_files_are_beside_it_in_the_mods_folder() {
        assert_eq!(beside("models/hat.gltf", "hat.bin").unwrap(), "models/hat.bin");
        assert_eq!(beside("hat.gltf", "tex/a.png").unwrap(), "tex/a.png");
        assert!(beside("models/hat.gltf", "../secret.bin").is_err());
        assert!(beside("models/hat.gltf", "/etc/passwd").is_err());
        assert!(beside("models/hat.gltf", "C:/x.bin").is_err());
        assert!(is_model("a/B.GLB") && is_model("x.gltf") && !is_model("x.obj"));
    }

    #[test]
    fn a_charge_is_given_back_when_its_model_is_let_go() {
        let l = Ledger::default();
        let id = ModId::new("me/mod");
        lock(&l).entry(id.clone()).or_default().bytes = 100;
        let c = Charge { ledger: Arc::clone(&l), owner: id.clone(), bytes: 60 };
        drop(c);
        assert_eq!(lock(&l)[&id].bytes, 40);
    }
}
