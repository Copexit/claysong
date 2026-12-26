//! An upscale recipe's job (docs/modding/textures.md#upscale-recipes): what the game writes for the launcher's
//! runner, and how it finds the runner's results. Ported from `host/texture_packs.c`'s upscale part.
//!
//! A mod's job is the folder `modcache/upscale/<owner>__<name>/<key>/` (`key` the recipe's, [`super::recipe::Upscale`]):
//!
//! - `in/<file>/<name>.png`: the game's own picture of each texture the patterns name (level 0 of the texture in the
//!   file the game is served for it, RGBA8 with its values as stored), written first;
//! - `in/sources.txt`: which served file each picture was made from (its path, size and time), so a later start makes
//!   only what changed; a line starting `x` a texture whose format the decoder does not take;
//! - `job.json`: the runner's job, written last, whole or not at all;
//! - `textures/<file>/<name>.png` and `done.json` (`{ "key": "<key>" }`, written last): the runner's, which the game
//!   then uses as the mod's pack.
//!
//! Made from the player's game, all of it stays on the player's PC.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::recipe::Upscale;
use super::{Index, Kind, MAX_SIDE};
use crate::json::write_string;

/// The jobs' folder, in the mods' cache folder.
pub const DIR: &str = "upscale";
/// The runner's job.
pub const JOB: &str = "job.json";
/// The runner says it is done.
pub const DONE: &str = "done.json";
/// What each picture was made from.
pub const SOURCES: &str = "in/sources.txt";
/// The most input pixels one job is given (its textures together: 2^28, 1 GB as RGBA8, 4 Gpx made at 4x): what the
/// patterns match past it is left out, the log saying how many.
pub const MOST_PIXELS: u64 = 1 << 28;

/// A mod's job's folder under the mods' cache folder: `upscale/<owner>__<name>/<key>/` (an id is `<owner>/<name>` of
/// a-z 0-9 . _ -: one folder).
#[must_use]
pub fn job_dir(id: &str, key: u64) -> String {
    let flat = id.replacen('/', "__", 1);
    format!("{DIR}/{flat}/{key:016x}/")
}

/// Whether `done.json`'s text says the job of this key is done.
#[must_use]
pub fn done(text: &str, key: u64) -> bool {
    text.contains("\"key\"") && text.contains(&format!("\"{key:016x}\""))
}

/// One texture of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTexture {
    /// Its file's RomFS path.
    pub file: String,
    /// Its name.
    pub name: String,
    /// Its format (nn::gfx's).
    pub format: u32,
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Its picture: in `in/` (`Some(true)`), a format the decoder does not take (`Some(false)`), or none yet.
    pub picture: Option<bool>,
    /// The file the game is served for it, as its `in/sources.txt` line names it (`<path>\t<size>\t<time>`).
    pub source: String,
}

impl JobTexture {
    fn stem(&self) -> &str {
        self.file.strip_suffix(".bntx.zs").unwrap_or(&self.file)
    }

    /// Its picture, under the job's folder.
    #[must_use]
    pub fn in_rel(&self) -> String {
        format!("in/{}/{}.png", self.stem(), self.name)
    }

    /// The image the runner writes for it, under the job's folder (as a pack names it).
    #[must_use]
    pub fn out_rel(&self) -> String {
        format!("textures/{}/{}.png", self.stem(), self.name)
    }

    /// Its line of `in/sources.txt`.
    #[must_use]
    pub fn source_line(&self) -> String {
        format!("{}\t{}\t{}", self.file, self.name, self.source)
    }
}

/// A job, collected at the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The mod.
    pub id: String,
    /// Its recipe.
    pub recipe: Upscale,
    /// The textures its patterns name, in the index's order.
    pub textures: Vec<JobTexture>,
    /// Left out: they would be made over [`MAX_SIDE`] a side (the game would not use the image).
    pub over_side: usize,
    /// Left out: past [`MOST_PIXELS`].
    pub over_most: usize,
}

/// Mod `id`'s recipe's job: the textures of the player's index its patterns name (plain 2D only), in the index's
/// order. Those whose image would be over [`MAX_SIDE`] a side, or past [`MOST_PIXELS`], are left out.
#[must_use]
pub fn collect(index: &Index, id: &str, recipe: &Upscale) -> Job {
    let mut job = Job { id: id.to_owned(), recipe: recipe.clone(), textures: Vec::new(), over_side: 0, over_most: 0 };
    let mut px = 0u64;
    for e in index.entries() {
        if e.kind != Kind::Plain2d || !recipe.matches(&e.file, &e.name) {
            continue;
        }
        let n = u64::from(e.width) * u64::from(e.height);
        let side = u64::from(MAX_SIDE);
        if u64::from(e.width) * u64::from(recipe.scale) > side || u64::from(e.height) * u64::from(recipe.scale) > side {
            job.over_side += 1;
            continue;
        }
        if px + n > MOST_PIXELS {
            job.over_most += 1;
            continue;
        }
        px += n;
        job.textures.push(JobTexture {
            file: e.file.clone(),
            name: e.name.clone(),
            format: e.format,
            width: e.width,
            height: e.height,
            picture: None,
            source: String::new(),
        });
    }
    job
}

/// The lines of an `in/sources.txt` (comments left out): what the pictures there were made from.
#[must_use]
pub fn sources_read(text: &str) -> BTreeSet<String> {
    text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect()
}

impl Job {
    /// Each texture's picture as the last start left it: one whose line (with its served file now in `source`) is in
    /// `sources` and whose picture is there (`has_picture`) is kept; one marked `x` is not decoded again. The textures
    /// to make, by index.
    pub fn keep(&mut self, sources: &BTreeSet<String>, has_picture: impl Fn(&str) -> bool) -> Vec<usize> {
        let mut need = Vec::new();
        for (k, t) in self.textures.iter_mut().enumerate() {
            if t.source.is_empty() {
                continue;
            }
            let line = t.source_line();
            if sources.contains(&line) && has_picture(&t.in_rel()) {
                t.picture = Some(true);
            } else if sources.contains(&format!("x\t{line}")) {
                t.picture = Some(false);
            } else {
                need.push(k);
            }
        }
        need
    }

    /// `in/sources.txt`'s text: what each picture there now was made from.
    #[must_use]
    pub fn sources_text(&self) -> String {
        let mut s = String::from(
            "# file\tname\tserved file's path\tits size\tits time; x first: a format not taken (made from your game, it \
             stays here)\n",
        );
        for t in &self.textures {
            match t.picture {
                Some(true) => s.push_str(&t.source_line()),
                Some(false) => s.push_str(&format!("x\t{}", t.source_line())),
                None => continue,
            }
            s.push('\n');
        }
        s
    }

    /// The runner's `job.json`: the model, scale and settings, and each texture whose picture is in `in/`, with its
    /// format and size, the image to write for it, its picture to read, and what it all comes to.
    #[must_use]
    pub fn json(&self) -> String {
        let r = &self.recipe;
        let q = |s: &str| {
            let mut o = String::new();
            let _ = write_string(&mut o, s);
            o
        };
        let mut s = format!(
            "{{\n  \"version\": 1,\n  \"key\": \"{:016x}\",\n  \"mod\": {},\n  \"model\": {{ \"url\": {}, \"sha256\": \"{}\", \
             \"format\": \"{}\" }},\n  \"scale\": {},\n  \"settings\": {{ \"tile\": {}, \"overlap\": {}, \"alpha\": \"{}\" }},\n  \
             \"note\": \"made from this game folder's own RomFS: it and what is made from it stay on this PC\",\n  \"textures\": [",
            r.key,
            q(&self.id),
            q(&r.url),
            r.sha256,
            r.format,
            r.scale,
            r.tile,
            r.overlap,
            r.alpha
        );
        let (mut n, mut px) = (0u64, 0u64);
        for t in self.textures.iter().filter(|t| t.picture == Some(true)) {
            let _ = write!(
                s,
                "{}\n    {{ \"file\": {}, \"name\": {}, \"format\": \"{:x}\", \"width\": {}, \"height\": {}, \"out\": {}, \"in\": {} }}",
                if n > 0 { "," } else { "" },
                q(&t.file),
                q(&t.name),
                t.format,
                t.width,
                t.height,
                q(&t.out_rel()),
                q(&t.in_rel())
            );
            px += u64::from(t.width) * u64::from(t.height);
            n += 1;
        }
        let scale = u64::from(r.scale);
        let _ = write!(
            s,
            "{}],\n  \"count\": {n},\n  \"pixels_in\": {px},\n  \"pixels_out\": {}\n}}\n",
            if n > 0 { "\n  " } else { "" },
            px * scale * scale
        );
        s
    }
}
