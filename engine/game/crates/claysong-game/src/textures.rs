//! Texture packs and recipes (`gfx.textures`): [`start`] at the game side's start, over the host's RomFS and the mods'
//! layers ([`HostGame`]), and `game.h`'s `game_texture_replacement*`, which the renderer reaches through `MkwVkHost`
//! (`gpu/vk/texture_pack.h`'s rules, `vk_texture.cpp`'s override). The work is [`api::textures`]'s; an upscale
//! recipe's job is written on a thread of its own, off the game's start.

use core::ffi::{c_char, c_int, c_void};
use std::collections::HashMap;
use std::ffi::CString;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use api::disk::OsDisk;
use api::textures::{self, Decoded, Game, Served};
use content::layers::LAYERS;

/// The largest game file read whole for its textures.
const FILE_MAX: usize = 1 << 30;
/// How long an upscale job waits for the renderer's decoder, from the game side's start.
const DECODER_WAIT: Duration = Duration::from_secs(10 * 60);

/// The game's files as the game side reads them: the host's RomFS (a .nup's index or a romfs folder) and the mods'
/// layers over it.
pub struct HostGame {
    since: Instant,
}

impl HostGame {
    /// One made now (its decoder's wait counts from now).
    #[must_use]
    pub fn new() -> Self {
        Self { since: Instant::now() }
    }
}

impl Default for HostGame {
    fn default() -> Self {
        Self::new()
    }
}

fn walk(rel: &str, depth: usize, dirs: &mut usize, out: &mut Vec<(String, u64)>) {
    *dirs += 1;
    if depth > 32 || *dirs > content::textures::MAX_DIRS {
        return;
    }
    let Some(entries) = host_sys::romfs::list(rel) else { return };
    for e in entries {
        let sub = if rel.is_empty() { e.name.clone() } else { format!("{rel}/{}", e.name) };
        if e.is_dir {
            walk(&sub, depth + 1, dirs, out);
        } else if content::textures::strip_ci(&sub, ".bntx.zs").is_some_and(|s| !s.is_empty()) {
            out.push((sub, e.size));
        }
    }
}

impl Game for HostGame {
    fn texture_files(&self) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        let mut dirs = 0;
        walk("", 0, &mut dirs, &mut out);
        if dirs > content::textures::MAX_DIRS {
            host_sys::log::warn(&format!(
                "texture packs: the RomFS has over {} folders: the rest are not indexed",
                content::textures::MAX_DIRS
            ));
        }
        out.sort();
        out
    }

    fn head(&self, rel: &str, want: usize) -> Option<(Vec<u8>, u64)> {
        let b = host_sys::romfs::zs_head(rel, want)?;
        Some((b, host_sys::romfs::zs_content_size(rel)))
    }

    fn served(&self, rel: &str) -> Option<Served> {
        if let Some(path) = LAYERS.file(rel) {
            let m = std::fs::metadata(&path).ok()?;
            let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            return Some(Served {
                source: path.to_string_lossy().into_owned(),
                size: m.len(),
                mtime: mtime.map_or(0, |d| d.as_secs()),
            });
        }
        host_sys::romfs::stat(rel).map(|size| Served { source: format!("romfs:{rel}"), size, mtime: 0 })
    }

    fn read_served(&self, rel: &str) -> Option<Vec<u8>> {
        match LAYERS.file(rel) {
            Some(path) => crate::host::zs_read_file(&path, FILE_MAX),
            None => host_sys::romfs::read_zs(rel, FILE_MAX),
        }
    }

    fn decode(&self, format: u32, width: u32, height: u32, gobs: u32, data: &[u8]) -> Decoded {
        // (the renderer is loaded by the window's thread: its decoder waited for, up to DECODER_WAIT from the start)
        loop {
            match host_sys::textures::decode(format, width, height, gobs, data) {
                host_sys::textures::Decoded::Done(rgba) => return Decoded::Done(rgba),
                host_sys::textures::Decoded::NotTaken => return Decoded::NotTaken,
                host_sys::textures::Decoded::Bad => return Decoded::Bad,
                host_sys::textures::Decoded::Never => return Decoded::NoDecoder,
                host_sys::textures::Decoded::Later if self.since.elapsed() >= DECODER_WAIT => {
                    return Decoded::NoDecoder;
                }
                host_sys::textures::Decoded::Later => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

/// An item icon's file, as the game's pause menu reads it: `UI/Tex/Icon/<item>.bntx.zs` (a mod's new item's is made
/// there by the content stage, `content::plan`).
fn icon_file(item: &str) -> String {
    format!("UI/Tex/Icon/{item}.bntx.zs")
}

/// How long an item's icon waits for the renderer's decoder (the images' thread, never the game's).
const ICON_DECODER_WAIT: Duration = Duration::from_secs(30);

/// The game's item icons for `<Icon item>` (`api::services::host::ItemIcons`): the file the game is served for the
/// item's icon, its first plain 2D texture's level 0 made RGBA8 by the renderer's decoder. Nothing of it is kept or
/// written: the pixels go to the mods' UI snapshot, which only the renderer reads.
pub struct ItemIcons;

impl api::services::host::ItemIcons for ItemIcons {
    fn icon(&self, item: &str) -> Result<(u32, u32, Vec<u8>), String> {
        let game = HostGame::new();
        let b = game.read_served(&icon_file(item)).ok_or_else(|| "the game has no icon of that name".to_owned())?;
        let t = content::textures::brtis(&b, b.len() as u64)
            .unwrap_or_default()
            .into_iter()
            .find(|t| t.kind == content::textures::Kind::Plain2d)
            .ok_or_else(|| "its icon file holds no picture Claysong reads".to_owned())?;
        let data = t.bytes(&b).ok_or_else(|| "its icon file is cut short".to_owned())?;
        let since = Instant::now();
        loop {
            match host_sys::textures::decode(t.format, t.width, t.height, t.gobs, data) {
                host_sys::textures::Decoded::Done(rgba) => return Ok((t.width, t.height, rgba)),
                host_sys::textures::Decoded::NotTaken => {
                    return Err(format!("its icon's format {:#x} is not one the decoder takes", t.format));
                }
                host_sys::textures::Decoded::Bad => return Err("its icon's data is shorter than its size".into()),
                host_sys::textures::Decoded::Never => return Err("the renderer did not load: no decoder".into()),
                host_sys::textures::Decoded::Later if since.elapsed() >= ICON_DECODER_WAIT => {
                    return Err("the renderer's decoder did not start in time".into());
                }
                host_sys::textures::Decoded::Later => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

fn log(lines: Vec<(bool, String)>) {
    for (warn, line) in lines {
        if warn {
            host_sys::log::warn(&line);
        } else {
            host_sys::log::info(&line);
        }
    }
}

/// The replacements' strings for the renderer, made once: `<file>:<name>` and the mod, for its log.
static NAMES: OnceLock<Vec<(CString, CString)>> = OnceLock::new();

/// The packs and recipes worked out (`packs`: the loader's [`api::loader::Loader::texture_packs`]) and kept for the
/// renderer, before it starts; the upscale jobs not done written on a thread of their own. Once.
pub fn start(game_dir: &Path, packs: &[api::textures::Pack]) {
    let cache_dir = game_dir.join("modcache");
    let game = HostGame::new();
    let mut state = textures::start(&OsDisk, &game, &cache_dir, packs);
    log(std::mem::take(&mut state.log));
    let jobs = std::mem::take(&mut state.jobs);
    let c = |s: &str| CString::new(s.replace('\0', "?")).unwrap_or_default();
    let _ = NAMES.set(state.replacements.iter().map(|r| (c(&r.label), c(&r.mod_id))).collect());
    textures::set(state);
    if jobs.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new().name("lsmod-upscale".into()).spawn(move || {
        for job in jobs {
            log(textures::write_job(&OsDisk, &game, &cache_dir, job));
        }
    });
    if spawned.is_err() {
        host_sys::log::warn("texture packs: the upscale jobs' thread could not start: their jobs are not written");
    }
}

/// The largest side a pack's image is given at (`game_texture_replacement_image`'s `max_side` 0).
pub const GAME_TEXTURE_PACK_MAX_SIDE: u32 = 8192;
const _: () = assert!(GAME_TEXTURE_PACK_MAX_SIDE == content::textures::MAX_SIDE);

/// `game.h`'s `GameTextureReplacement`.
#[repr(C)]
pub struct GameTextureReplacement {
    /// The data's full hash.
    pub hash: u64,
    /// Its signature.
    pub signature: u64,
    /// Its size.
    pub size: u64,
    /// `<file>:<name>`.
    pub name: *const c_char,
    /// The mod.
    pub mod_id: *const c_char,
}

/// Replacement `i`: 1 with it in `*out` (its strings live as long as the process), 0 past the last. Any thread.
///
/// # Safety
///
/// `out` must be null or writable for one `GameTextureReplacement`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_texture_replacement(i: c_int, out: *mut GameTextureReplacement) -> c_int {
    let (Ok(i), false) = (usize::try_from(i), out.is_null()) else { return 0 };
    let (Some(r), Some((name, mod_id))) = (textures::state().replacements.get(i), NAMES.get().and_then(|n| n.get(i)))
    else {
        return 0;
    };
    // SAFETY: the caller's contract: out is writable.
    unsafe {
        out.write(GameTextureReplacement {
            hash: r.hash,
            signature: r.signature,
            size: r.size,
            name: name.as_ptr(),
            mod_id: mod_id.as_ptr(),
        });
    }
    1
}

/// The images handed to the renderer, by their pixels' address, until it gives them back.
static IMAGES: Mutex<Option<HashMap<usize, Vec<u8>>>> = Mutex::new(None);

/// Replacement `i`'s image decoded to RGBA8 (`*w` x `*h`, at most `max_side` a side; 0: the most), given back with
/// `game_texture_replacement_free`; null when it cannot be read (the log says why). Any thread.
///
/// # Safety
///
/// `w` and `h` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_texture_replacement_image(
    i: c_int,
    max_side: u32,
    w: *mut u32,
    h: *mut u32,
) -> *mut c_void {
    let Ok(i) = usize::try_from(i) else { return core::ptr::null_mut() };
    let Some(r) = textures::state().replacements.get(i) else { return core::ptr::null_mut() };
    if w.is_null() || h.is_null() {
        return core::ptr::null_mut();
    }
    match textures::image(&OsDisk, r, max_side) {
        Ok(img) => {
            // SAFETY: the caller's contract: w and h are writable.
            unsafe {
                w.write(img.width);
                h.write(img.height);
            }
            let mut px = img.rgba;
            let p = px.as_mut_ptr();
            IMAGES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .insert(p as usize, px);
            p.cast()
        }
        Err(why) => {
            host_sys::log::warn(&format!(
                "texture packs: {}: {}: {why} (the game's own texture is drawn)",
                r.mod_id,
                r.image.display()
            ));
            core::ptr::null_mut()
        }
    }
}

/// An image `game_texture_replacement_image` gave, given back. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_texture_replacement_free(pixels: *mut c_void) {
    if let Some(m) = IMAGES.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        m.remove(&(pixels as usize));
    }
}
