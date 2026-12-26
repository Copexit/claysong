//! Recipes (the Modding API spec's 6.3): a mod that lists `gfx.textures` may carry a `recipe.json`, data saying how
//! the game's pictures are made bigger, with two parts, each optional. Ported from `host/modapi/recipes.c`.
//!
//! ```json
//! { "renderTargets": { "sunShadow": 2 },
//!   "upscale": { "model": { "url": "https://...", "sha256": "<64 hex>", "format": "onnx" }, "scale": 4,
//!                "textures": ["*_Alb", "Tex/Grass*"], "settings": { "tile": 256, "overlap": 16, "alpha": "separate" } } }
//! ```
//!
//! **renderTargets**: how large some of the game's render targets are drawn. Each name is one of [`TARGETS`] (only
//! targets the game side already sizes for a setting of its own), and each scale is taken as the largest size that
//! target has which is not more than asked ([`level`]). It stands in for that setting's Auto: a setting the player
//! chose wins. Two mods sizing one target: the later in the list wins, and the log names both.
//!
//! **upscale**: an upscale pack as a recipe (a copy made from a game file is never distributed). The model is named by
//! its address and its SHA-256, in a weight-only format (ONNX, safetensors: never one that can carry code); the
//! launcher's runner downloads it, checks the hash, and runs it confined on the player's own textures. The game runs
//! no model and fetches nothing: it writes the runner's job and uses its results ([`super::upscale`]).
//!
//! For authors: docs/modding/textures.md#recipes and #upscale-recipes; the rules:
//! docs/dev/reference/architecture.md#render-target-recipes.

use crate::json::{self, Json};

/// The recipe's file, beside the mod's `mod.toml`.
pub const FILE: &str = "recipe.json";
/// The largest recipe read.
pub const MAX_BYTES: usize = 64 << 10;
/// Mods with an upscale recipe at once.
pub const UPSCALE_MODS: usize = 64;
/// A recipe's texture patterns, at most.
pub const PATTERNS: usize = 256;
const PATTERN_BYTES: usize = 256;
const URL_BYTES: usize = 2048;

/// A render target a recipe may size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    /// Its name in a recipe.
    pub name: &'static str,
    /// Its sizes as scales of the game's own, smallest first.
    pub scales: &'static [f64],
    /// Its sizes in pixels a side, as the log says them.
    pub pixels: &'static [u32],
}

/// The sun's shadow cascades: the game's 1600, then the two larger sizes Shadow resolution has (2200, 3072).
pub const SUN_SHADOW: usize = 0;

/// The targets a recipe may size: each one the game side already sizes for a setting of its own (sunShadow: Graphics'
/// Shadow resolution, the shadows system mod), so a recipe can never make the game draw into a target of a size its
/// code was not run with.
pub const TARGETS: [Target; 1] =
    [Target { name: "sunShadow", scales: &[1.0, 2200.0 / 1600.0, 3072.0 / 1600.0], pixels: &[1600, 2200, 3072] }];

/// The target of that name (case matters, as in a manifest).
#[must_use]
pub fn target(name: &str) -> Option<usize> {
    TARGETS.iter().position(|t| t.name == name)
}

/// The size a recipe's scale gives target `t`: the largest it has that is not more than the scale asks (5% over is
/// taken: 2 gives 3072, the game's 1.92), as its index in the target's sizes; `None` for a scale below 1 or past 4, or
/// not finite. A recipe never makes a target smaller than the game's own, nor larger than asked.
#[must_use]
pub fn level(t: usize, scale: f64) -> Option<usize> {
    let t = TARGETS.get(t)?;
    if !(1.0..=4.0).contains(&scale) {
        return None;
    }
    t.scales.iter().rposition(|&s| s <= scale * 1.05)
}

/// An upscale recipe, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upscale {
    /// The model's address.
    pub url: String,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
    /// `"onnx"` or `"safetensors"`.
    pub format: String,
    /// 2, 3 or 4.
    pub scale: u32,
    /// The runner's tiles, px a side.
    pub tile: u32,
    /// Their overlap, px.
    pub overlap: u32,
    /// `"separate"`, `"model"` or `"keep"`.
    pub alpha: String,
    /// The texture patterns.
    pub patterns: Vec<String>,
    /// The job's key: a number made from the whole recipe (a changed recipe is a new job).
    pub key: u64,
}

fn fnv(h: u64, s: &str) -> u64 {
    let h = s.bytes().fold(h, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    (h ^ u64::from(b'\n')).wrapping_mul(0x100_0000_01b3)
}

/// A `https` address with a host and no credentials, of printable ASCII with no space or backslash.
#[must_use]
pub fn url_ok(u: &str) -> bool {
    if u.len() < 9 || u.len() > URL_BYTES || !u.starts_with("https://") {
        return false;
    }
    let host = &u[8..];
    let end = host.find(['/', '?', '#']).unwrap_or(host.len());
    end > 0 && !host[..end].contains('@') && u.bytes().all(|c| c > b' ' && c < 0x7F && c != b'\\')
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A texture pattern: 1 to 256 bytes of a-z, A-Z, 0-9, `_ - . / * ?`; no leading or trailing `/`, no empty, `.` or
/// `..` part.
#[must_use]
pub fn pattern_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= PATTERN_BYTES
        && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-./*?".contains(&c))
        && p.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

/// A glob (`*` any run, `?` one character; any case) over all of `s`.
#[must_use]
pub fn glob(p: &str, s: &str) -> bool {
    let (p, s) = (p.as_bytes(), s.as_bytes());
    let (mut pi, mut si) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, si));
            pi += 1;
        } else if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&s[si])) {
            pi += 1;
            si += 1;
        } else if let Some((sp, ss)) = star {
            pi = sp + 1;
            si = ss + 1;
            star = Some((sp, ss + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

impl Upscale {
    /// Whether its patterns name texture `name` of `file` (a pattern with a `/` matched over `<file without
    /// .bntx.zs>/<name>`, one without over the name).
    #[must_use]
    pub fn matches(&self, file: &str, name: &str) -> bool {
        let stem = file.strip_suffix(".bntx.zs").unwrap_or(file);
        let full = format!("{stem}/{name}");
        self.patterns.iter().any(|p| if p.contains('/') { glob(p, &full) } else { glob(p, name) })
    }
}

/// The upscale part of a recipe (`o`, its value), checked: the recipe, or why it is not used.
pub fn read_upscale(o: &Json) -> Result<Upscale, String> {
    let fields = |o: &Json, what: &str, known: &[&str]| -> Result<(), String> {
        let members = o.as_object().ok_or_else(|| format!("{what}: not used"))?;
        for (k, _) in members {
            if !known.contains(&k.as_str()) {
                let k: String = k.chars().take(64).collect();
                return Err(format!(
                    "{} has no field \"{k}\" ({}): not used",
                    what.split(' ').next().unwrap_or(what),
                    known.join(", ")
                ));
            }
        }
        Ok(())
    };
    fields(
        o,
        "upscale is an object { model, scale, textures, settings? }",
        &["model", "scale", "textures", "settings"],
    )?;
    let model = o.get("model").filter(|m| m.as_object().is_some());
    let model = model.ok_or("upscale.model is an object { url, sha256, format }: not used")?;
    fields(model, "upscale.model is an object { url, sha256, format }", &["url", "sha256", "format"])?;
    let url = model.get("url").and_then(Json::as_str).filter(|u| url_ok(u)).ok_or_else(|| {
        format!("upscale.model.url is a https address (no user or password, at most {URL_BYTES} bytes): not used")
    })?;
    let sha = model
        .get("sha256")
        .and_then(Json::as_str)
        .filter(|s| hex64(s))
        .ok_or("upscale.model.sha256 is the model file's SHA-256, 64 lowercase hex digits: not used")?;
    let format = model.get("format").and_then(Json::as_str).filter(|f| matches!(*f, "onnx" | "safetensors")).ok_or(
        "upscale.model.format is \"onnx\" or \"safetensors\": a model's weights only, never a format that can carry code \
         (a pickle, .pt, .pth, .ckpt): not used",
    )?;
    let scale = o.get("scale").and_then(Json::as_f64).filter(|s| [2.0, 3.0, 4.0].contains(s));
    let scale = scale.ok_or("upscale.scale is 2, 3 or 4: not used")? as u32;
    let tex = o.get("textures").and_then(Json::as_array).filter(|t| !t.is_empty() && t.len() <= PATTERNS);
    let tex = tex.ok_or_else(|| {
        format!(
            "upscale.textures is a list of 1 to {PATTERNS} patterns of the textures' names (\"*_Alb\", \"Tex/Grass*\"): \
             not used"
        )
    })?;
    let mut patterns = Vec::with_capacity(tex.len());
    for e in tex {
        match e.as_str() {
            Some(p) if pattern_ok(p) => patterns.push(p.to_owned()),
            other => {
                let p: String = other.unwrap_or("?").chars().take(64).collect();
                return Err(format!(
                    "upscale.textures: \"{p}\" is no pattern (a-z, A-Z, 0-9, _ - . / * ?; no leading '/', no \"..\"): \
                     not used"
                ));
            }
        }
    }
    let (mut tile, mut overlap, mut alpha) = (256u32, 16u32, "separate");
    if let Some(s) = o.get("settings") {
        let what = "upscale.settings is an object { tile?, overlap?, alpha? }";
        fields(s, what, &["tile", "overlap", "alpha"])?;
        let whole = |v: &Json, lo: i64, hi: i64| v.as_whole().filter(|n| (lo..=hi).contains(n));
        if let Some(v) = s.get("tile") {
            tile = whole(v, 64, 2048)
                .ok_or("upscale.settings.tile is a whole number of px from 64 to 2048: not used")?
                as u32;
        }
        if let Some(v) = s.get("overlap") {
            overlap = whole(v, 0, 128)
                .ok_or("upscale.settings.overlap is a whole number of px from 0 to 128: not used")?
                as u32;
        }
        if let Some(v) = s.get("alpha") {
            alpha = v
                .as_str()
                .filter(|a| matches!(*a, "model" | "separate" | "keep"))
                .ok_or("upscale.settings.alpha is \"model\", \"separate\" or \"keep\": not used")?;
        }
    }
    if overlap * 2 >= tile {
        return Err("upscale.settings.overlap is under half a tile: not used".into());
    }
    let mut key = fnv(0xcbf2_9ce4_8422_2325, "claysong upscale recipe 1");
    key = fnv(fnv(fnv(key, url), sha), format);
    key = fnv(fnv(key, &format!("{scale} {tile} {overlap}")), alpha);
    for p in &patterns {
        key = fnv(key, p);
    }
    Ok(Upscale {
        url: url.to_owned(),
        sha256: sha.to_owned(),
        format: format.to_owned(),
        scale,
        tile,
        overlap,
        alpha: alpha.to_owned(),
        patterns,
        key,
    })
}

/// A render target's size a recipe chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sized {
    /// The target ([`TARGETS`]' index).
    pub target: usize,
    /// Its size ([`Target::scales`]' index).
    pub level: usize,
    /// The mod whose recipe it is.
    pub owner: String,
}

/// The recipes of the mods that are on, read in the list's order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recipes {
    /// Each target's size, when a recipe sizes it.
    pub targets: [Option<Sized>; TARGETS.len()],
    /// The upscale recipes, by mod.
    pub upscales: Vec<(String, Upscale)>,
}

impl Recipes {
    /// Mod `id`'s recipe, text of `recipe.json`: what it sizes taken (a later mod wins a target an earlier one set)
    /// and its upscale; each refusal and each size taken a line to log (`warn`, text).
    pub fn read(&mut self, id: &str, text: &[u8]) -> Vec<(bool, String)> {
        let mut log = Vec::new();
        let mut say = |warn: bool, s: String| log.push((warn, format!("recipes: {id}: {s}")));
        let o = match json::parse(text) {
            Ok(o) if o.as_object().is_some() => o,
            Ok(_) => {
                say(true, format!("{FILE} is not a JSON object: not used"));
                return log;
            }
            Err(e) => {
                say(true, format!("{FILE} is not a JSON object ({e}): not used"));
                return log;
            }
        };
        for (k, _) in o.as_object().unwrap_or_default() {
            if k != "renderTargets" && k != "upscale" {
                let k: String = k.chars().take(64).collect();
                say(true, format!("{FILE} has no field \"{k}\" (renderTargets, upscale): left out"));
            }
        }
        let (targets, upscale) = (o.get("renderTargets"), o.get("upscale"));
        if let Some(u) = upscale {
            match read_upscale(u) {
                Err(why) => say(true, why),
                Ok(_) if self.upscales.iter().any(|(m, _)| m == id) => {
                    say(true, "a second upscale recipe of one mod: not used".into());
                }
                Ok(_) if self.upscales.len() >= UPSCALE_MODS => {
                    say(true, format!("more than {UPSCALE_MODS} mods have an upscale recipe: this one is not used"));
                }
                Ok(u) => {
                    say(
                        false,
                        format!(
                            "upscale {}x by the model {}... ({}), the textures of {} patterns: job {:016x}",
                            u.scale,
                            &u.sha256[..12],
                            u.format,
                            u.patterns.len(),
                            u.key
                        ),
                    );
                    self.upscales.push((id.to_owned(), u));
                }
            }
        }
        if targets.is_none() && upscale.is_none() {
            say(true, format!("{FILE} has neither renderTargets nor upscale: not used"));
        }
        let Some(targets) = targets else { return log };
        let Some(members) = targets.as_object() else {
            say(true, format!("{FILE}'s renderTargets is to be an object of scales by target"));
            return log;
        };
        for (name, v) in members {
            let Some(t) = target(name) else {
                let known: Vec<&str> = TARGETS.iter().map(|t| t.name).collect();
                let name: String = name.chars().take(64).collect();
                say(
                    true,
                    format!(
                        "\"{name}\" is no render target the game can size (it can: {}): left out",
                        known.join(", ")
                    ),
                );
                continue;
            };
            let scale = v.as_f64();
            let Some(l) = scale.and_then(|s| level(t, s)) else {
                say(true, format!("{name}'s scale is a number from 1 to 4: left out"));
                continue;
            };
            if let Some(was) = &self.targets[t] {
                say(false, format!("sizes {name} too: the later in the list, {id}, wins over {}", was.owner));
            }
            self.targets[t] = Some(Sized { target: t, level: l, owner: id.to_owned() });
            say(
                false,
                format!(
                    "{name} at {} (scale {} asked) where its setting is Auto",
                    TARGETS[t].pixels[l],
                    scale.unwrap_or_default()
                ),
            );
        }
        log
    }

    /// Mod `id`'s upscale recipe.
    #[must_use]
    pub fn upscale(&self, id: &str) -> Option<&Upscale> {
        self.upscales.iter().find(|(m, _)| m == id).map(|(_, u)| u)
    }
}
