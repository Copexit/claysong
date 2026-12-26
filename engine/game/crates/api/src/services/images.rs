//! A mod's own images (an Image's `src`, a Canvas's image command): a PNG of its folder, read and decoded on one thread
//! of the game side's (`lsmod-images`, made at the first image any mod shows, below the game's threads), capped by
//! image and by mod.
//!
//! One more source shares the set and its caps: the game's icon of an item (`<Icon item>`), read from the game's own
//! UI textures through the host's [`ItemIcons`] on the same thread. It never reaches a script: its pixels go to the
//! renderer alone.
//!
//! The decoding thread only reads a job's folder and path and writes its answer under the job's lock; every state a
//! frame can see is changed on the main thread ([`ImageSet::frame`], at the frame's end), so a frame's view of an
//! image never changes. An image is one file of one mod: the nodes and draw lists naming it share it. The mod's set
//! keeps the images its tree holds now ([`ImageSet::retain`] after each batch); a frame that lists one keeps its
//! pixels (an `Arc`) for as long as it lives. With no image shown nothing here runs: no thread, no allocation.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::disk::Disk;
use crate::services::host::ItemIcons;

/// `MKWVK_UI_IMAGE_*`: an image's state as a frame shows it.
pub mod image_state {
    /// Being read and decoded.
    pub const LOADING: u8 = 0;
    /// Its pixels are there.
    pub const READY: u8 = 1;
    /// It failed: its place is shown.
    pub const FAILED: u8 = 2;
}

/// One image as the renderer takes it (`MkwVkUiImage`): its pixels held for as long as the frame that lists it is.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Image {
    /// The image's, never reused in a run.
    pub id: u32,
    /// [`image_state`].
    pub state: u8,
    /// Pixels across, when ready.
    pub w: u32,
    /// Pixels down.
    pub h: u32,
    /// `w * h * 4` bytes, RGBA8, rows top first, when ready.
    pub rgba: Option<Arc<[u8]>>,
}

/// Distinct image files a mod shows at once.
pub const IMAGES: usize = 64;
/// One PNG file, at most bytes.
pub const IMAGE_FILE_BYTES: usize = 4 << 20;
/// One image's width or height, at most pixels.
pub const IMAGE_SIDE: u32 = 2048;
/// One image decoded (RGBA8), at most bytes.
pub const IMAGE_BYTES: usize = 4 << 20;
/// A mod's images decoded, all together, at most bytes.
pub const IMAGES_BYTES: usize = 16 << 20;
/// A `src`'s bytes, at most.
pub const IMAGE_PATH: usize = 256;

/// Whether `p` names a PNG file of a mod's folder as a `src` may: 1 to 256 bytes of parts split by `/`, each of a-z,
/// A-Z, 0-9, `.`, `_` and `-` and neither `.` nor `..`, ending `.png` (any case). `Err` says why not.
pub fn path_ok(p: &str) -> Result<(), String> {
    let shown: String = p.chars().take(80).collect();
    if p.is_empty() || p.len() > IMAGE_PATH {
        return Err("an image's src is a path of 1 to 256 bytes in the mod's folder".into());
    }
    let parts: Vec<&str> = p.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() && i + 1 == parts.len() && i > 0 {
            return Err(format!("\"{shown}\" names a folder, not a PNG file"));
        }
        if part.is_empty() || *part == "." || *part == ".." {
            return Err(format!(
                "\"{shown}\": an image's src is a path inside the mod's folder (\"images/icon.png\": no leading '/', no \
                 empty, \".\" or \"..\" part)"
            ));
        }
        if !part.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
            return Err(format!("\"{shown}\": an image's src is made of a-z, A-Z, 0-9, '.', '_', '-' and '/'"));
        }
    }
    if p.len() < 5 || !p[p.len() - 4..].eq_ignore_ascii_case(".png") {
        return Err(format!("\"{shown}\": an image is a PNG file of the mod's (its name ends .png)"));
    }
    Ok(())
}

/// Whether `src` is one UI takes: a PNG of the mod's folder ([`path_ok`]) or an item's icon (`item:` and its name,
/// [`item_ok`]: an Icon's `item`).
pub fn ui_src_ok(src: &str) -> Result<(), String> {
    if let Some(n) = src.strip_prefix(game_ui::ops::ITEM_PREFIX) {
        return item_ok(n);
    }
    path_ok(src)
}

/// Whether `name` is an item's name as `<Icon item>` takes it (an actor's of the game's: letters, digits and '_', 1 to
/// 63 bytes); `Err` says why not.
pub fn item_ok(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 63 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        let shown: String = name.chars().take(40).collect();
        return Err(format!(
            "\"{shown}\" is not an item's name (the game's, as items.held() and content.read name it: \"Item_Bomb\")"
        ));
    }
    Ok(())
}

/// Where an image's pixels come from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// A PNG of the mod's folder, by its path.
    File(String),
    /// The game's icon of an item, by the item's name.
    Item(String),
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::File(p) => f.write_str(p),
            Source::Item(n) => write!(f, "(the icon of {n})"),
        }
    }
}

/// What a set's frame reads its images from.
pub struct Sources<'a> {
    /// The mod's folder.
    pub root: Option<&'a PathBuf>,
    /// The files.
    pub disk: &'a Arc<dyn Disk>,
    /// The game's item icons (none: an item's icon fails).
    pub icons: Option<&'a Arc<dyn ItemIcons>>,
}

/// The decoding thread's answer: the pixels, or why not.
type Answer = Result<(u32, u32, Vec<u8>), String>;

/// What the thread does for one image.
enum Work {
    /// A PNG of the mod's folder.
    File { root: Option<PathBuf>, path: String, disk: Arc<dyn Disk> },
    /// The game's icon of an item.
    Item { name: String, icons: Option<Arc<dyn ItemIcons>> },
}

/// One image to decode: what the thread reads, and where it puts its answer.
struct Job {
    work: Work,
    label: String,
    answer: Mutex<Option<Answer>>,
}

impl Job {
    fn run(&self) -> Answer {
        let (root, path, disk) = match &self.work {
            Work::Item { name, icons } => {
                let Some(icons) = icons else { return Err("this game has no reader of its item icons".into()) };
                let (w, h, px) = icons.icon(name)?;
                if w == 0 || h == 0 || w > IMAGE_SIDE || h > IMAGE_SIDE || px.len() != (w as usize) * (h as usize) * 4 {
                    return Err(format!("its icon is {w} x {h} pixels: not one the mods' UI shows"));
                }
                return Ok((w, h, px));
            }
            Work::File { root, path, disk } => (root, path, disk),
        };
        let Some(root) = root else { return Err("the mod has no folder to read it from".into()) };
        let bytes = disk.read_inside(root, path, IMAGE_FILE_BYTES).map_err(|e| e.to_string())?;
        let img = content::assets::png::decode_rgba(&bytes, IMAGE_SIDE).map_err(|e| e.to_string())?;
        if (img.width as usize) * (img.height as usize) * 4 > IMAGE_BYTES {
            return Err(format!(
                "it is {} x {} pixels: an image may be at most {IMAGE_BYTES} bytes decoded (1024 x 1024, 2048 x 512)",
                img.width, img.height
            ));
        }
        Ok((img.width, img.height, img.rgba))
    }
}

/// The one decoding thread, made at the first job; `None` when it could not be made.
static DECODER: OnceLock<Option<Mutex<Sender<Arc<Job>>>>> = OnceLock::new();
/// Images made in this run: an image's id is never used again.
static NEXT_ID: AtomicU32 = AtomicU32::new(0);

static INLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A fake game's images decoded on the main thread, in the frame each is made (`mod test`): what a test sees
/// at a frame's end is then never the decoding thread's luck. The game's never are.
pub fn set_inline(on: bool) {
    INLINE.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn inline() -> bool {
    INLINE.load(std::sync::atomic::Ordering::Relaxed)
}

fn decoder() -> Option<&'static Mutex<Sender<Arc<Job>>>> {
    DECODER
        .get_or_init(|| {
            let (tx, rx) = channel::<Arc<Job>>();
            let made = std::thread::Builder::new().name("lsmod-images".into()).stack_size(256 << 10).spawn(move || {
                host_sys::run::thread_background(); // (the together step's binding of hos_thread_background)
                while let Ok(job) = rx.recv() {
                    let a = job.run();
                    *job.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(a);
                }
            });
            made.ok().map(|_| Mutex::new(tx))
        })
        .as_ref()
}

#[derive(Debug, Clone)]
enum State {
    /// Made in this frame: queued at its end.
    New,
    /// The thread has it.
    Queued(Arc<JobRef>),
    /// Its pixels, counted in the mod's bytes.
    Ready { w: u32, h: u32, rgba: Arc<[u8]> },
    /// It failed: its place is shown.
    Failed,
}

/// A job as the set keeps it (opaque to `Debug`).
struct JobRef(Arc<Job>);

impl std::fmt::Debug for JobRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.label)
    }
}

/// One image of a mod's.
#[derive(Debug, Clone)]
struct Entry {
    id: u32,
    source: Source,
    state: State,
    why: String,
    told: bool,
}

/// A mod's images: the ones its tree holds, and the bytes of those decoded.
#[derive(Debug, Default)]
pub struct ImageSet {
    entries: Vec<Entry>,
    bytes: usize,
}

impl ImageSet {
    /// The mod's image of `src`, made (its decoding queued at the frame's end) when it has none: its id. A `src` is
    /// a path of the mod's folder, or an item's icon. `Err`: a path [`path_ok`] refuses, or a new
    /// image past [`IMAGES`].
    pub fn get(&mut self, src: &str) -> Result<u32, String> {
        if let Some(n) = src.strip_prefix(game_ui::ops::ITEM_PREFIX) {
            return self.item(n);
        }
        path_ok(src)?;
        self.of(Source::File(src.to_owned()))
    }

    /// The game's icon of the item `name` (`<Icon item>`): its id, as [`ImageSet::get`]'s.
    pub fn item(&mut self, name: &str) -> Result<u32, String> {
        item_ok(name)?;
        self.of(Source::Item(name.to_owned()))
    }

    fn of(&mut self, source: Source) -> Result<u32, String> {
        if let Some(e) = self.entries.iter().find(|e| e.source == source) {
            return Ok(e.id);
        }
        if self.entries.len() >= IMAGES {
            let shown: String = source.to_string().chars().take(80).collect();
            return Err(format!("a mod may show {IMAGES} images at once (\"{shown}\" would be one more)"));
        }
        // (wrapping: ids are never given back, and every mod's batches count; 0 is no image's)
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed).wrapping_add(1).max(1);
        self.entries.push(Entry { id, source, state: State::New, why: String::new(), told: false });
        Ok(id)
    }

    /// Only the images in `used` kept (the tree's after a batch): the others let go (a frame may still hold their
    /// pixels).
    pub fn retain(&mut self, used: &std::collections::BTreeSet<u32>) {
        let mut freed = 0;
        self.entries.retain(|e| {
            let keep = used.contains(&e.id);
            if !keep && let State::Ready { rgba, .. } = &e.state {
                freed += rgba.len();
            }
            keep
        });
        self.bytes -= freed;
    }

    /// How many it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// It holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Bytes of its images decoded.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Image `id` as a frame shows it now.
    #[must_use]
    pub fn view(&self, id: u32) -> Option<Image> {
        let e = self.entries.iter().find(|e| e.id == id)?;
        Some(match &e.state {
            State::Ready { w, h, rgba } => {
                Image { id, state: image_state::READY, w: *w, h: *h, rgba: Some(Arc::clone(rgba)) }
            }
            State::Failed => Image { id, state: image_state::FAILED, ..Image::default() },
            State::New | State::Queued(_) => Image { id, state: image_state::LOADING, ..Image::default() },
        })
    }

    /// The main thread, once a frame: the new images' decoding queued, the decoded ones taken (counted against the
    /// mod: past [`IMAGES_BYTES`] one fails), each failure logged once. `true` when an image a frame lists changed.
    pub fn frame(&mut self, mod_id: &str, from: &Sources<'_>) -> bool {
        let mut changed = false;
        let mut bytes = self.bytes;
        for e in &mut self.entries {
            // (twice in a fake game: the answer it decoded at once taken in the same frame)
            for _ in 0..if inline() { 2 } else { 1 } {
                match &e.state {
                    State::New => {
                        let work = match &e.source {
                            Source::Item(name) => Work::Item { name: name.clone(), icons: from.icons.cloned() },
                            _ => Work::File {
                                root: from.root.cloned(),
                                path: e.source.to_string(),
                                disk: Arc::clone(from.disk),
                            },
                        };
                        let job = Arc::new(Job { work, label: e.source.to_string(), answer: Mutex::new(None) });
                        // (a fake game's ([`set_inline`], `mod test`) decodes it here, its answer taken below in
                        //  this frame: a test sees the image ready or failed at the frame's end, never by the thread's luck)
                        let sent = if inline() {
                            let a = job.run();
                            *job.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(a);
                            true
                        } else {
                            decoder().is_some_and(|tx| {
                                tx.lock().unwrap_or_else(PoisonError::into_inner).send(Arc::clone(&job)).is_ok()
                            })
                        };
                        if sent {
                            e.state = State::Queued(Arc::new(JobRef(job)));
                        } else {
                            e.state = State::Failed;
                            "the game could not start its thread for images".clone_into(&mut e.why);
                            changed = true;
                        }
                    }
                    State::Queued(job) => {
                        let Some(a) = job.0.answer.lock().unwrap_or_else(PoisonError::into_inner).take() else {
                            continue;
                        };
                        changed = true;
                        match a {
                            Ok((w, h, px)) if bytes + px.len() > IMAGES_BYTES => {
                                e.why = format!(
                                    "the mod's images would come to {} bytes decoded, over the {IMAGES_BYTES} a mod's may (16 MiB)",
                                    bytes + px.len()
                                );
                                let _ = (w, h);
                                e.state = State::Failed;
                            }
                            Ok((w, h, px)) => {
                                bytes += px.len();
                                e.state = State::Ready { w, h, rgba: Arc::from(px) };
                            }
                            Err(why) => {
                                e.why = why;
                                e.state = State::Failed;
                            }
                        }
                    }
                    State::Ready { .. } | State::Failed => {}
                }
            }
            if matches!(e.state, State::Failed) && !e.told {
                e.told = true;
                host_sys::log::warn(&format!(
                    "script runtime: {mod_id}: its image {} is not shown: {}",
                    e.source, e.why
                ));
            }
        }
        self.bytes = bytes;
        changed
    }

    /// Whether [`ImageSet::frame`] has anything to do: an image to queue, one with the thread, or a failure not told.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.entries.iter().any(|e| match e.state {
            State::New | State::Queued(_) => true,
            State::Failed => !e.told,
            State::Ready { .. } => false,
        })
    }

    /// (tests) Waits until no image of the set is with the thread any more (at most 5 s); the next
    /// [`ImageSet::frame`] takes the answers.
    pub fn settle(&self) {
        let t0 = std::time::Instant::now();
        while t0.elapsed() < std::time::Duration::from_secs(5) {
            let waiting = self.entries.iter().any(|e| match &e.state {
                State::Queued(j) => j.0.answer.lock().unwrap_or_else(PoisonError::into_inner).is_none(),
                _ => false,
            });
            if !waiting {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::MemDisk;

    #[test]
    fn a_src_is_a_png_inside_the_mods_folder() {
        assert!(path_ok("images/icon.png").is_ok());
        assert!(path_ok("A.PNG").is_ok());
        assert!(path_ok("/abs.png").unwrap_err().contains("no leading '/'"));
        assert!(path_ok("../up.png").unwrap_err().contains("\"..\""));
        assert!(path_ok("dir/").unwrap_err().contains("names a folder"));
        assert!(path_ok("a b.png").unwrap_err().contains("made of"));
        assert!(path_ok("pic.jpg").unwrap_err().contains("ends .png"));
        assert!(path_ok(&"a".repeat(260)).is_err());
    }

    #[test]
    fn an_image_is_one_a_file_and_capped_at_64() {
        let mut s = ImageSet::default();
        let a = s.get("a.png").unwrap();
        assert_eq!(s.get("a.png").unwrap(), a);
        for i in 1..IMAGES {
            s.get(&format!("i{i}.png")).unwrap();
        }
        assert!(s.get("one-more.png").unwrap_err().contains("64 images"));
        s.retain(&[a].into_iter().collect());
        assert_eq!(s.len(), 1);
        assert_eq!(s.view(a).map(|v| v.state), Some(image_state::LOADING));
    }

    #[test]
    fn a_missing_file_fails_and_is_shown_failed() {
        host_sys::fake::reset();
        let disk: Arc<dyn Disk> = Arc::new(MemDisk::new());
        let mut s = ImageSet::default();
        let id = s.get("none.png").unwrap();
        let root = PathBuf::from("/m");
        let from = Sources { root: Some(&root), disk: &disk, icons: None };
        s.frame("me/a", &from);
        s.settle();
        assert!(s.frame("me/a", &from));
        assert_eq!(s.view(id).map(|v| v.state), Some(image_state::FAILED));
        assert_eq!(s.bytes(), 0);
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;
    use crate::disk::MemDisk;

    /// The game's icons, made up: a 2 x 1 icon for `Item_Bomb`, none for anything else.
    struct Icons;
    impl ItemIcons for Icons {
        fn icon(&self, item: &str) -> Result<(u32, u32, Vec<u8>), String> {
            if item == "Item_Bomb" { Ok((2, 1, vec![9; 8])) } else { Err("the game has no icon of that name".into()) }
        }
    }

    #[test]
    fn an_items_icon_is_read_through_the_games_reader() {
        host_sys::fake::reset();
        let disk: Arc<dyn Disk> = Arc::new(MemDisk::new());
        let icons: Arc<dyn ItemIcons> = Arc::new(Icons);
        let mut s = ImageSet::default();
        assert!(s.item("Item Bomb").is_err() && s.item("").is_err());
        let bomb = s.item("Item_Bomb").unwrap();
        assert_eq!(s.item("Item_Bomb").unwrap(), bomb, "one image an item");
        assert_ne!(s.get("Item_Bomb.png").unwrap(), bomb, "a file of that name is another image");
        let none = s.item("Item_Nothing").unwrap();
        let from = Sources { root: None, disk: &disk, icons: Some(&icons) };
        s.frame("me/a", &from);
        s.settle();
        assert!(s.frame("me/a", &from));
        let v = s.view(bomb).unwrap();
        assert_eq!((v.state, v.w, v.h), (image_state::READY, 2, 1));
        assert_eq!(s.view(none).map(|v| v.state), Some(image_state::FAILED));
        assert_eq!(s.bytes(), 8);
    }
}
