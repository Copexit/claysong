//! What the engine's settings do to each other, the game's alone: the Quality preset's tables, Auto (this PC) (its
//! choice at a start, its Render resolution for the upscaler that runs, its tuning in play), Set up for a weak laptop, a
//! low-spec first start, and the Render resolution held to the Upscaler's stops. The renderer reports facts (this PC's
//! hardware, what it measured in play) and runs the values it is given; it makes none of these rules. The Render
//! resolution's steps are also the renderer's (`gpu/vk/upscaler_rows.h`, which it runs): a test holds the two together.
//!
//! Values here are the options file's (a choice's `first` plus its index), as [`crate::options_store`] reads them.

/// The Upscaler row's values (`upscaler_rows.h`): the game's own network, DLSS, DLAA, FSR 3.1, FSR 4, its native AA, Off,
/// XeSS and its Native AA.
pub mod up {
    /// The game's own network.
    pub const GAME: i64 = 0;
    /// NVIDIA DLSS.
    pub const DLSS: i64 = 1;
    /// NVIDIA DLAA.
    pub const DLAA: i64 = 2;
    /// AMD FSR 3.1.
    pub const FSR3: i64 = 3;
    /// AMD FSR 4.
    pub const FSR4: i64 = 4;
    /// AMD FSR 4's native AA.
    pub const FSR4_AA: i64 = 5;
    /// No upscaler.
    pub const OFF: i64 = 6;
    /// Intel XeSS.
    pub const XESS: i64 = 7;
    /// Intel XeSS's Native AA.
    pub const XESS_AA: i64 = 8;
    /// How many.
    pub const COUNT: i64 = 9;
}

/// The Render resolution's values' shares of the output in percent (`kPercent`): 0 Auto, then 100, 75, 67, 50, 58, 33,
/// 42, 83 and 92.
pub const PERCENT: [i64; 10] = [0, 100, 75, 67, 50, 58, 33, 42, 83, 92];
/// The game's own network's Render resolution steps (`kGameSteps`).
pub(crate) const GAME_STEPS: [i64; 5] = [0, 1, 2, 3, 4];
/// DLSS's, FSR 4's and XeSS's modes (`kDlssSteps`).
pub const DLSS_STEPS: [i64; 5] = [0, 3, 5, 4, 6];
/// FSR 3.1's (`kFsr3Steps`).
pub const FSR3_STEPS: [i64; 9] = [0, 1, 9, 8, 2, 3, 5, 4, 6];
/// Off's (`kOffSteps`).
pub const OFF_STEPS: [i64; 6] = [0, 1, 2, 3, 4, 6];
/// The slider of the engines with a Native (`kSlider`): 92 % down to 33 %.
pub const SLIDER: [i64; 7] = [9, 8, 2, 3, 5, 4, 6];

fn percent(v: i64) -> i64 {
    usize::try_from(v).ok().and_then(|i| PERCENT.get(i).copied()).unwrap_or(0)
}

fn full_scale(u: i64) -> bool {
    matches!(u, up::DLAA | up::FSR4_AA | up::XESS_AA)
}

fn scales_by_mode(u: i64) -> bool {
    matches!(u, up::DLSS | up::FSR3 | up::FSR4 | up::XESS)
}

fn engine(u: i64) -> i64 {
    match u {
        up::DLAA => up::DLSS,
        up::FSR4_AA => up::FSR4,
        up::XESS_AA => up::XESS,
        u => u,
    }
}

fn has_native(engine: i64) -> bool {
    matches!(engine, up::DLSS | up::FSR4 | up::XESS)
}

fn steps(u: i64) -> &'static [i64] {
    if u == up::FSR3 {
        &FSR3_STEPS
    } else if scales_by_mode(u) {
        &DLSS_STEPS
    } else if u == up::OFF {
        &OFF_STEPS
    } else {
        &GAME_STEPS
    }
}

/// `snap`: `v` as one of the upscaler's steps, itself when it is one, else the nearest in size (the larger on a tie);
/// Auto stays Auto, and a full-size upscaler leaves `v` as it is.
fn snap(u: i64, v: i64) -> i64 {
    if full_scale(u) || percent(v) == 0 {
        return if percent(v) == 0 { 0 } else { v };
    }
    let (mut best, mut best_d) = (v, i64::MAX);
    for &s in steps(u) {
        if s == v {
            return v;
        }
        if percent(s) == 0 {
            continue;
        }
        let d = (percent(s) - percent(v)).abs();
        if d < best_d || (d == best_d && percent(s) > percent(best)) {
            (best, best_d) = (s, d);
        }
    }
    best
}

/// `slider_snap`: `v` as one of [`SLIDER`]'s stops, the nearest by size (the first on a tie); Auto stays.
fn slider_snap(v: i64) -> i64 {
    if percent(v) == 0 {
        return 0;
    }
    let (mut best, mut best_d) = (SLIDER[0], i64::MAX);
    for &s in &SLIDER {
        let d = (percent(s) - percent(v)).abs();
        if d < best_d {
            (best, best_d) = (s, d);
        }
    }
    best
}

/// `snap_render`: the Render resolution `v` on the stops the upscaler `u` takes.
#[must_use]
pub fn snap_render(u: i64, v: i64) -> i64 {
    if has_native(engine(u)) { slider_snap(v) } else { snap(u, v) }
}

/// A Render resolution stop that is the engine's Native (full scale), not a percentage (`kNativeStop`).
pub const NATIVE_STOP: i64 = -1;
/// The Render resolution Dynamic resolution's Off falls back to with none remembered: Quality, 67 %.
pub const QUALITY: i64 = 3;

/// The engine's full-scale Native (`native_of`): DLAA, FSR 4's AA, XeSS's AA; `None` for one with none.
fn native_of(engine: i64) -> Option<i64> {
    match engine {
        up::DLSS => Some(up::DLAA),
        up::FSR4 => Some(up::FSR4_AA),
        up::XESS => Some(up::XESS_AA),
        _ => None,
    }
}

/// Whether a Render resolution value is a fixed stop (a percentage), not Auto.
#[must_use]
pub fn fixed_stop(v: i64) -> bool {
    percent(v) != 0
}

/// `dynamic_resolution_on`: Dynamic resolution as its row shows it, from the Upscaler and the Render resolution: on
/// for Auto (0) where the upscaler does not run at full scale.
#[must_use]
pub fn dynamic_resolution_on(u: i64, res: i64) -> bool {
    !full_scale(u) && percent(res) == 0
}

/// `toggle_dynamic_resolution`: Dynamic resolution turned on or off, as `(resolution, upscaler)` lines, keeping the
/// last fixed stop in `last_fixed` across the toggles (Quality 67 % with none; Native when it left one). On: Auto (0),
/// and a full-scale upscaler goes to its engine. Off: the last fixed stop on the engine's steps, or its Native again.
#[must_use]
pub fn toggle_dynamic_resolution(u: i64, res: i64, enable: bool, last_fixed: &mut i64) -> (i64, i64) {
    let e = engine(u);
    if enable {
        if full_scale(u) && native_of(e).is_some() {
            *last_fixed = NATIVE_STOP;
        } else if percent(res) != 0 {
            *last_fixed = res;
        }
        return (0, e);
    }
    if *last_fixed == NATIVE_STOP
        && let Some(native) = native_of(e)
    {
        return (res, native);
    }
    let pick = if percent(*last_fixed) != 0 { *last_fixed } else { QUALITY };
    let snapped = snap_render(e, pick);
    (if percent(snapped) != 0 { snapped } else { QUALITY }, e)
}

/// The capability that lets an Upscaler value run (`LsCapabilities.has`), `None` for those that always run.
fn upscaler_cap(u: i64) -> Option<&'static str> {
    Some(match u {
        up::DLSS => "dlss",
        up::DLAA => "dlaa",
        up::FSR3 => "fsr3",
        up::FSR4 => "fsr4",
        up::FSR4_AA => "fsr4Aa",
        up::XESS => "xess",
        up::XESS_AA => "xessAa",
        _ => return None,
    })
}

/// The upscaler that runs for the Upscaler row's `u` on this PC: `u` when it can run here (`has` the capability's), else
/// the game's own, as the renderer falls back.
#[must_use]
pub fn running_upscaler(u: i64, has: impl Fn(&str) -> bool) -> i64 {
    if !(0..up::COUNT).contains(&u) {
        return up::GAME;
    }
    match upscaler_cap(u) {
        Some(cap) if !has(cap) => up::GAME,
        _ => u,
    }
}

/// The Quality preset's tiers' rows, Minimum to Ultra: Render resolution, Window scaling
/// filter, Sharpness, Frame pacing, Game speed and Profile.
pub const PRESETS: [[i64; 6]; 5] = [
    [4, 2, 30, 1, 1, 1], // Minimum (4GB VRAM / iGPU)
    [2, 2, 30, 1, 1, 1], // Low (6GB VRAM)
    [1, 1, 30, 1, 1, 0], // Balanced (8GB VRAM)
    [1, 2, 40, 1, 1, 0], // High (12GB VRAM)
    [1, 2, 50, 1, 1, 0], // Ultra (16GB+ VRAM)
];
/// The keys of [`PRESETS`]' columns.
pub const PRESET_KEYS: [&str; 6] =
    ["resolution", "upscaling", "sharpness", "frame_pacing", "game_speed", "handheld_profile"];
/// The Quality preset's Auto (this PC).
pub const AUTO_PRESET: i64 = 6;

/// What Auto (this PC) chose for this PC (the renderer's `auto_choice`, from `LsCapabilities`): its tier (0 none yet),
/// Upscaler and Render resolution (0 the tier's).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutoChoice {
    /// 1 Minimum to 5 Ultra, 0 not known.
    pub tier: i64,
    /// Its Upscaler row value.
    pub upscaler: i64,
    /// Its Render resolution row value, 0 the tier's.
    pub resolution: i64,
}

/// The lines a Quality preset `p` sets, given the Upscaler row's value now and whether
/// an upscaler runs here. Custom (0) sets `memory_budget` alone; Auto (6) with no choice yet sets nothing. The preset
/// itself is not among them (the caller set it); the Shadow resolution's Auto is [`SHADOW_RESOLUTION`]'s.
#[must_use]
pub fn preset_lines(p: i64, dlss: i64, has: impl Fn(&str) -> bool, auto: AutoChoice) -> Vec<(&'static str, i64)> {
    if p == AUTO_PRESET {
        if auto.tier < 1 || auto.tier > 5 {
            return Vec::new();
        }
        // (the Upscaler first: the tier's Render resolution is snapped to it)
        let mut out = vec![("dlss", auto.upscaler)];
        out.extend(preset_lines(auto.tier, auto.upscaler, &has as &dyn Fn(&str) -> bool, AutoChoice::default()));
        let set = |out: &mut Vec<(&'static str, i64)>, k: &'static str, v: i64| {
            if let Some(l) = out.iter_mut().find(|l| l.0 == k) {
                l.1 = v;
            } else {
                out.push((k, v));
            }
        };
        if auto.tier == 1 {
            set(&mut out, "upscaling", 0);
            set(&mut out, "sharpness", 0);
        }
        set(&mut out, "handheld_profile", 0);
        if auto.resolution != 0 {
            set(&mut out, "resolution", snap_render(running_upscaler(auto.upscaler, &has), auto.resolution));
        }
        return out;
    }
    let mut out = Vec::new();
    if let Some(row) = usize::try_from(p - 1).ok().and_then(|i| PRESETS.get(i)) {
        out.extend(PRESET_KEYS.iter().zip(row).map(|(k, v)| (*k, *v)));
        let res = snap_render(running_upscaler(dlss, &has), row[0]);
        out[0].1 = res;
    }
    out.push(("memory_budget", p.clamp(0, 5)));
    out
}

/// The shadows system mod's setting a tier sets to its Auto (0): `(mod's key, value)`.
pub const SHADOW_RESOLUTION: (&str, i32) = ("shadow_resolution", 0);

/// Set up for a weak laptop (the Debug tab's button, on integrated graphics): Minimum's rows and mip trimming, the
/// handheld profile, then lighter still: the game's own upscaler at its share nearest 33 %, the plain window scale, no
/// made frames, Intel's shaders built one at a time and quick compute builds; the Quality preset Custom, and the Shadow
/// resolution's Auto ([`SHADOW_RESOLUTION`]). An i3-1115G4's UHD Graphics ran Forest Village and the Great Tree at 3-6 fps
/// docked at 2048 x 1152 without it.
#[must_use]
pub fn weak_laptop_lines() -> Vec<(&'static str, i64)> {
    vec![
        ("frame_pacing", 1),
        ("game_speed", 1),
        ("handheld_profile", 1),
        ("memory_budget", 1),
        ("dlss", up::GAME),
        ("resolution", snap_render(up::GAME, 6)),
        ("upscaling", 0),
        ("sharpness", 0),
        ("frame_generation", 0),
        ("intel_shader_compiles", 2),
        ("intel_quick_compute_builds", 1),
        ("quality_preset", 0),
    ]
}

/// A first start on a PC the renderer runs as low spec (`RX_VK_LOW_SPEC`, its capabilities' `low_spec`): Minimum's
/// rows, then the plain window scale, Minimum's mip trimming; the preset left as it is. `dlss`: the Upscaler row's value,
/// `has`: what runs here. With the Shadow resolution's Auto ([`SHADOW_RESOLUTION`]).
#[must_use]
pub fn low_spec_lines(dlss: i64, has: impl Fn(&str) -> bool) -> Vec<(&'static str, i64)> {
    vec![
        ("resolution", snap_render(running_upscaler(dlss, has), 4)),
        ("frame_pacing", 1),
        ("game_speed", 1),
        ("handheld_profile", 1),
        ("upscaling", 0),
        ("sharpness", 0),
        ("memory_budget", 1),
    ]
}

/// Whether Auto (this PC) sets its rows once the renderer knows the card: on a first start (no settings file) unless
/// `auto_off` (`RX_VK_AUTO_PRESET=0`, or a low-spec start); else on Auto when the hardware's `fingerprint` is not the
/// one it chose for before (`auto_for`, 0 none). A fingerprint of 0 (not known) sets nothing.
#[must_use]
pub fn auto_chooses(first: bool, preset: i64, fingerprint: u64, auto_for: u64, auto_off: bool) -> bool {
    if fingerprint == 0 || (first && auto_off) {
        return false;
    }
    first || (preset == AUTO_PRESET && fingerprint != auto_for)
}

/// The Render resolution Auto (this PC) moves to when the upscaler that runs is not the one it chose
/// (`resolution_for`): the tier's own while another runs and the resolution is still the choice's; the choice's again
/// once its upscaler runs and the resolution is the tier's own. `running`: the upscaler that runs for the Upscaler row,
/// `res` the Render resolution now; `None`: nothing to move.
#[must_use]
pub fn auto_resolution_for(auto: AutoChoice, running: i64, res: i64) -> Option<i64> {
    if !(1..=5).contains(&auto.tier) || auto.upscaler == up::GAME || auto.resolution == 0 {
        return None;
    }
    let own = usize::try_from(auto.tier - 1).ok().and_then(|i| PRESETS.get(i)).map_or(0, |r| r[0]);
    let chosen = snap_render(auto.upscaler, auto.resolution);
    let e = engine(running);
    let to = if e != auto.upscaler && res == chosen && own != chosen {
        own
    } else if e == auto.upscaler && res == own && own != chosen {
        auto.resolution
    } else {
        return None;
    };
    let to = snap_render(running, to);
    (to != res).then_some(to)
}

/// What the renderer measured in play over its last windows (`LsRendererStatus.auto_load`, `gpu/vk/auto_settings.h`
/// `measure`): a fact, whatever the settings say; what to do with it is [`auto_tune`]'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// Frames missed (under 95 % of the cap) with the GPU over 90 % of the cap's frame time.
    Over,
    /// Frames missed, the GPU under 90 % of it and idle a quarter of the frame shown or more: the CPU holds it.
    CpuBound,
    /// The cap held, the GPU under 50 % of its frame time.
    Room,
    /// Neither.
    Held,
}

impl Load {
    /// The status's number (`LS_LOAD_*`); `None` for 0, nothing measured yet.
    #[must_use]
    pub fn of(n: u8) -> Option<Self> {
        Some(match n {
            1 => Self::Over,
            2 => Self::CpuBound,
            3 => Self::Room,
            4 => Self::Held,
            _ => return None,
        })
    }
}

/// The most steps Auto (this PC)'s tuning makes on one PC.
pub const AUTO_MAX_STEPS: i64 = 2;

/// Auto (this PC)'s tuning so far, kept in the `auto_steps` setting (`<steps>,<went_down>`) so a restart keeps the
/// no-seesaw rule: at most [`AUTO_MAX_STEPS`] steps, never one up after one down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tuning {
    /// The steps made.
    pub steps: i64,
    /// One of them was down.
    pub went_down: bool,
}

impl Tuning {
    /// `auto_steps`'s text read (`"2,1"`); none for anything else.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut it = text.trim().split(',').map(|p| p.trim().parse::<i64>().ok());
        match (it.next().flatten(), it.next().flatten()) {
            (Some(s), Some(d)) => Self { steps: s.max(0), went_down: d != 0 },
            _ => Self::default(),
        }
    }

    /// As `auto_steps` keeps it.
    #[must_use]
    pub fn text(self) -> String {
        format!("{},{}", self.steps, u8::from(self.went_down))
    }
}

/// What the tuning does with a measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tuned {
    /// The Render resolution to this: one step lighter or heavier.
    Step(i64),
    /// The CPU holds the frame rate: nothing changed, done for this run (not for good: early in play pipelines may
    /// still compile and textures stream in).
    CpuBound,
    /// Done on this PC (`auto_tuned` set to `auto_for`), the resolution kept.
    Settled,
}

/// The largest Render resolution the tuning raises to (`best_step`): Quality (67 %) for DLSS, FSR 3.1 and FSR 4, 100 %
/// for the game's own and Off; never a full-scale Native, whose larger images 8 GB cards ran out of memory with.
#[must_use]
pub fn best_step(u: i64) -> i64 {
    if matches!(u, up::DLSS | up::FSR3 | up::FSR4) { QUALITY } else { 1 }
}

/// `step`: the upscaler `u`'s Render resolution step after `v` (`dir` > 0: the next, smaller one) or before it.
#[must_use]
pub fn step(u: i64, v: i64, dir: i64) -> i64 {
    if full_scale(u) {
        return v;
    }
    let s = steps(u);
    let n = s.len();
    if let Some(i) = s.iter().position(|&x| x == v) {
        return s[(i + if dir > 0 { 1 } else { n - 1 }) % n];
    }
    // (not a step: where it would sit, Auto first and then the larger shares first)
    let p = percent(v);
    let mut pos = 1;
    while pos < n && percent(s[pos]) > p {
        pos += 1;
    }
    if dir > 0 { s[pos % n] } else { s[pos - 1] }
}

/// Auto (this PC)'s tuning in play (the renderer's `auto_settings.h` rules, the game's now): `u` the upscaler that runs,
/// `res` the Render resolution. One step smaller where frames are missed and the GPU is why; one larger, up to
/// [`best_step`], with room to spare and no step down before; at most [`AUTO_MAX_STEPS`]; else settled. `None`: no steps
/// to move along (Native, or Auto's dynamic share): nothing done.
#[must_use]
pub fn auto_tune(load: Load, u: i64, res: i64, t: &mut Tuning) -> Option<Tuned> {
    if full_scale(u) || percent(res) == 0 {
        return None;
    }
    let (lighter, heavier) = (step(u, res, 1), step(u, res, -1));
    let can_lighter = lighter != 0 && percent(lighter) < percent(res);
    let can_heavier = heavier != 0 && percent(heavier) > percent(res) && percent(heavier) <= percent(best_step(u));
    Some(match load {
        Load::Over if can_lighter && t.steps < AUTO_MAX_STEPS => {
            t.steps += 1;
            t.went_down = true;
            Tuned::Step(lighter)
        }
        Load::CpuBound => Tuned::CpuBound,
        Load::Room if can_heavier && !t.went_down && t.steps < AUTO_MAX_STEPS => {
            t.steps += 1;
            Tuned::Step(heavier)
        }
        _ => Tuned::Settled,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn dynamic_resolution_toggles_as_the_renderers_row_did() {
        let mut last = QUALITY;
        // (on from a fixed stop: Auto, the stop kept; off again: the stop back)
        assert_eq!(toggle_dynamic_resolution(up::DLSS, 5, true, &mut last), (0, up::DLSS));
        assert_eq!(last, 5);
        assert!(dynamic_resolution_on(up::DLSS, 0) && !dynamic_resolution_on(up::DLSS, 5));
        assert_eq!(toggle_dynamic_resolution(up::DLSS, 0, false, &mut last), (5, up::DLSS));
        // (on from DLAA: its engine, Native kept; off: DLAA again)
        assert_eq!(toggle_dynamic_resolution(up::DLAA, 0, true, &mut last), (0, up::DLSS));
        assert_eq!(last, NATIVE_STOP);
        assert_eq!(toggle_dynamic_resolution(up::DLSS, 0, false, &mut last), (0, up::DLAA));
        assert!(!dynamic_resolution_on(up::DLAA, 0), "a full-scale upscaler is never dynamic");
        // (none remembered: Quality)
        let mut none = 0;
        assert_eq!(toggle_dynamic_resolution(up::DLSS, 0, false, &mut none), (QUALITY, up::DLSS));
    }

    use super::*;

    fn repo_file(rel: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(rel);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The numbers of `constexpr int <name>[] = {...};` in a C++ file.
    fn c_array(src: &str, name: &str) -> Vec<i64> {
        let at = src.find(&format!("constexpr int {name}[] = {{")).unwrap_or_else(|| panic!("{name} not found"));
        let body = &src[at..];
        let open = body.find('{').unwrap_or(0) + 1;
        let close = body.find('}').unwrap_or(0);
        body[open..close].split(',').map(|n| n.trim().parse().unwrap_or_else(|_| panic!("{name}: {n}"))).collect()
    }

    #[test]
    fn the_render_resolution_tables_are_the_renderers() {
        let src = repo_file("gpu/vk/upscaler_rows.h");
        assert_eq!(c_array(&src, "kPercent"), PERCENT);
        assert_eq!(c_array(&src, "kGameSteps"), GAME_STEPS);
        assert_eq!(c_array(&src, "kDlssSteps"), DLSS_STEPS);
        assert_eq!(c_array(&src, "kFsr3Steps"), FSR3_STEPS);
        assert_eq!(c_array(&src, "kOffSteps"), OFF_STEPS);
        assert_eq!(c_array(&src, "kSlider"), SLIDER);
        assert!(src.contains(
            "enum { GAME = 0, DLSS = 1, DLAA = 2, FSR3 = 3, FSR4 = 4, FSR4_AA = 5, OFF = 6, XESS = 7, XESS_AA = 8, kUpscalers = 9 };"
        ));
    }

    #[test]
    fn the_tiers_render_resolution_is_auto_settings() {
        // (Auto (this PC)'s tuning starts from its tier's Render resolution, gpu/vk/auto_settings.h kTierResolution,
        // index 0 none; the presets' column is the same)
        let tiers = c_array(&repo_file("gpu/vk/auto_settings.h"), "kTierResolution");
        assert_eq!(tiers[0], 0);
        assert_eq!(tiers[1..], PRESETS.map(|r| r[0]));
    }

    #[test]
    fn auto_chooses_on_a_first_start_and_when_the_hardware_changes() {
        assert!(auto_chooses(true, 0, 7, 0, false), "a first start");
        assert!(!auto_chooses(true, 0, 7, 0, true), "RX_VK_AUTO_PRESET=0 or a low-spec first start: the defaults kept");
        assert!(!auto_chooses(true, 0, 0, 0, false), "no fingerprint yet: nothing");
        assert!(auto_chooses(false, AUTO_PRESET, 7, 6, false), "on Auto, another PC");
        assert!(!auto_chooses(false, AUTO_PRESET, 7, 7, false), "on Auto, the same PC");
        assert!(!auto_chooses(false, 3, 7, 6, false), "another preset: Auto never comes back by itself");
    }

    #[test]
    fn autos_render_resolution_follows_the_upscaler_that_runs() {
        // (High with DLSS Quality 67 % chosen: the game's own runs instead (an old driver), back to the tier's own 100 %;
        // DLSS again, back to the choice; a step the tuning made is left alone)
        let high = AutoChoice { tier: 4, upscaler: up::DLSS, resolution: 3 };
        let chosen = snap_render(up::DLSS, 3);
        assert_eq!(auto_resolution_for(high, up::GAME, chosen), Some(1));
        assert_eq!(auto_resolution_for(high, up::DLSS, chosen), None, "DLSS chosen and running: as it is");
        assert_eq!(auto_resolution_for(high, up::DLSS, 1), Some(chosen), "DLSS running again at the tier's own");
        assert_eq!(auto_resolution_for(high, up::GAME, step(up::GAME, 1, 1)), None, "a step the tuning made");
        // (Low with FSR 4 Performance 50 %, the game's own runs: Low's own 75 %)
        let low = AutoChoice { tier: 2, upscaler: up::FSR4, resolution: 4 };
        assert_eq!(auto_resolution_for(low, up::GAME, snap_render(up::FSR4, 4)), Some(2));
        let own = AutoChoice { tier: 3, upscaler: up::GAME, resolution: 0 };
        assert_eq!(auto_resolution_for(own, up::GAME, 1), None, "the game's own chosen: as it is");
    }

    #[test]
    fn autos_tuning_steps_at_most_twice_and_never_back_up() {
        let mut t = Tuning::default();
        // (the game's own at 100 %: frames missed with the GPU the cause, one step lighter, 75 %)
        assert_eq!(auto_tune(Load::Over, up::GAME, 1, &mut t), Some(Tuned::Step(2)));
        assert_eq!((t.steps, t.went_down), (1, true));
        assert_eq!(auto_tune(Load::Room, up::GAME, 2, &mut t), Some(Tuned::Settled), "after a step down, never up");
        let mut t = Tuning::default();
        assert_eq!(auto_tune(Load::Room, up::GAME, 2, &mut t), Some(Tuned::Step(1)), "room: one step heavier");
        assert_eq!(auto_tune(Load::Room, up::GAME, 1, &mut t), Some(Tuned::Settled), "at the best step: no further");
        let mut t = Tuning::default();
        assert_eq!(
            auto_tune(Load::Room, up::DLSS, 3, &mut t),
            Some(Tuned::Settled),
            "DLSS's best is Quality, never Native"
        );
        let mut t = Tuning { steps: AUTO_MAX_STEPS, went_down: true };
        assert_eq!(auto_tune(Load::Over, up::GAME, 3, &mut t), Some(Tuned::Settled), "two steps: no third");
        let mut t = Tuning::default();
        assert_eq!(
            auto_tune(Load::CpuBound, up::GAME, 1, &mut t),
            Some(Tuned::CpuBound),
            "the CPU holds it: nothing changed"
        );
        assert_eq!(t.steps, 0);
        assert_eq!(auto_tune(Load::Over, up::GAME, 4, &mut t), Some(Tuned::Settled), "no lighter step left: kept");
        assert_eq!(auto_tune(Load::Over, up::DLAA, 1, &mut t), None, "Native: no steps");
        assert_eq!(auto_tune(Load::Over, up::DLSS, 0, &mut t), None, "Auto's dynamic share: no steps");
        assert_eq!(Tuning::parse("2,1"), Tuning { steps: 2, went_down: true });
        assert_eq!(Tuning::parse(""), Tuning::default());
        assert_eq!(Tuning { steps: 1, went_down: false }.text(), "1,0");
    }

    #[test]
    fn a_weak_laptop_is_minimums_rows_and_lighter_still() {
        let lines = weak_laptop_lines();
        let get = |k: &str| lines.iter().find(|l| l.0 == k).map(|l| l.1);
        assert_eq!(get("dlss"), Some(up::GAME));
        assert_eq!(get("resolution"), Some(snap_render(up::GAME, 6)));
        assert_eq!((get("upscaling"), get("sharpness"), get("frame_generation")), (Some(0), Some(0), Some(0)));
        assert_eq!((get("memory_budget"), get("quality_preset")), (Some(1), Some(0)), "Minimum's trimming, Custom");
        let low = low_spec_lines(up::GAME, |_| true);
        assert!(
            low.contains(&("resolution", 4)) && low.contains(&("memory_budget", 1)) && low.contains(&("upscaling", 0))
        );
        assert!(low.iter().all(|l| l.0 != "quality_preset"), "a low-spec start leaves the preset");
    }

    #[test]
    fn a_preset_snaps_its_resolution_to_the_upscaler() {
        let all = |_: &str| true;
        let none = |_: &str| false;
        // (Minimum's 50 % is on DLSS's slider; Balanced's 100 % is not: its nearest stop, 92 %)
        assert_eq!(preset_lines(1, up::DLSS, all, AutoChoice::default())[0], ("resolution", 4));
        assert_eq!(preset_lines(3, up::DLSS, all, AutoChoice::default())[0], ("resolution", 9));
        assert_eq!(preset_lines(3, up::GAME, all, AutoChoice::default())[0], ("resolution", 1));
        assert_eq!(preset_lines(3, up::DLSS, none, AutoChoice::default())[0], ("resolution", 1), "DLSS not here");
        assert_eq!(preset_lines(0, 0, all, AutoChoice::default()), [("memory_budget", 0)]);
        let a = preset_lines(AUTO_PRESET, 0, all, AutoChoice { tier: 1, upscaler: up::DLSS, resolution: 6 });
        assert!(
            a.contains(&("dlss", up::DLSS)) && a.contains(&("upscaling", 0)) && a.contains(&("handheld_profile", 0))
        );
        assert!(a.contains(&("resolution", 6)) && a.contains(&("memory_budget", 1)));
        assert!(preset_lines(AUTO_PRESET, 0, all, AutoChoice::default()).is_empty(), "no choice yet");
        assert_eq!(a[0], ("dlss", up::DLSS), "Auto's Upscaler first: the tier's Render resolution is snapped to it");
        for p in 0..=AUTO_PRESET {
            let auto = AutoChoice { tier: 3, upscaler: up::DLSS, resolution: 0 };
            assert!(
                preset_lines(p, 0, all, auto).iter().all(|l| l.0 != "output_res"),
                "{p}: no preset sets the Output resolution (read at the start, before the card is known)"
            );
        }
    }

    /// The settings a Quality preset sets (its columns, the Shadow resolution's Auto, the memory budget and the preset
    /// itself) turn the preset to Custom when they change, and every other saved setting is presetExempt and leaves it:
    /// but the Upscaler, which moves Render resolution to its own steps, so the preset's resolution may not hold.
    #[test]
    fn a_setting_no_preset_sets_leaves_the_preset_alone() {
        use api::settings::{SettingDecl, Store};
        let set: Vec<&str> =
            PRESET_KEYS.iter().copied().chain([SHADOW_RESOLUTION.0, "memory_budget", "quality_preset"]).collect();
        let decls: Vec<SettingDecl> =
            crate::options_store::area_decls().into_iter().filter(|d| d.store == Store::Options).collect();
        assert!(decls.len() >= 30, "{} saved settings", decls.len());
        for d in &decls {
            let wanted = !set.contains(&&*d.key) && d.key != "dlss";
            assert_eq!(d.preset_exempt, wanted, "{}: presetExempt", d.key);
        }
    }

    /// Frame generation, its multiplier, who makes the frames and the Game frame rate cap are no preset's: presetExempt,
    /// at once (no restart), and set by no preset's lines.
    #[test]
    fn presets_leave_frame_generation_and_the_frame_rate_cap() {
        let decls = crate::options_store::area_decls();
        for key in ["frame_generation", "frame_generation_multiplier", "frame_generation_by", "frame_rate_cap"] {
            let d = decls.iter().find(|d| d.key == key).unwrap_or_else(|| panic!("{key} declared"));
            assert!(d.preset_exempt && !d.restart, "{key}: a row a preset leaves alone, at once");
            for p in 0..=5 {
                assert!(
                    preset_lines(p, 0, |_| true, AutoChoice::default()).iter().all(|l| l.0 != key),
                    "{p} sets {key}"
                );
            }
            let auto = AutoChoice { tier: 3, upscaler: 1, resolution: 2 };
            assert!(preset_lines(AUTO_PRESET, 1, |_| true, auto).iter().all(|l| l.0 != key), "Auto sets {key}");
        }
        assert_eq!(decls.iter().find(|d| d.key == "frame_rate_cap").map(|d| &*d.label), Some("Game frame rate cap"));
    }
}
