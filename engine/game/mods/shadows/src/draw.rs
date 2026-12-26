//! What the mod asks of the renderer's drawing of the shadows (`gfx.programs`), from its settings: the tree-shadow
//! mask evened out over frames, and a depth bias on the characters' and the sun's shadow maps. The renderer knows none
//! of it (it was `gpu/vk/vk_draw.cpp`'s `mask_stabilize` and its shadow-map biases, and the switches `RX_VK_MASK_BLEND`,
//! `RX_VK_MASK_RADIUS`, `RX_VK_SHADOW_BIAS` and `RX_VK_CASCADE_BIAS`): which program is the mask and which targets are
//! the shadow maps is this mod's to know. Game-free: [`requests`] is what the mod hooks for its settings.

use serde_json::{Value, json};

/// The game's tree-shadow pass: a full-screen draw that writes G and B of an RGBA8 mask at the scene's size, MIN blended.
/// It offsets each pixel's shadow-map lookup by a normal it rebuilds from a gather of the neighbouring depths; on grass
/// blades and leaf edges those neighbours flip between the blade and the ground behind it with the camera's sub-pixel
/// shift, so pixels flip between lit and shadowed every frame: fast thin streaks over sunlit ground, which the
/// console's TAAU averages away. The mask's G and B blended with their last result smooth them.
pub const TREE_MASK: &str = "3427a1dbefd5e02c";
/// The mask's channels the pass writes.
pub const TREE_MASK_CHANNELS: &str = "gb";

/// The characters' own shadow maps are square, depth only and at most this many texels a side (`1e26755d` projects
/// them on the screen); the sun's cascades are larger.
pub const CHARACTER_MAP_MAX: u32 = 768;
/// The sun's maps past this side take [`SUN_BIAS_WIDE`] by default (Highest on a picture wider than 16:9; issue 2274).
pub const SUN_WIDE_PAST: u32 = 4096;
/// The characters' bias by default (units, slope): their stored depth moved away from the light, or they shadow
/// themselves whole (Hero and the ferns black in the shade, while the ground behind them keeps their shadow).
pub const CHARACTER_BIAS: Bias = Bias { units: 250_000.0, slope: 0.0 };
/// The sun's bias by default on a map past [`SUN_WIDE_PAST`]; none on a smaller one.
pub const SUN_BIAS_WIDE: Bias = Bias { units: 3.0, slope: 4.0 };

/// A depth bias: Vulkan's constant and slope factors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bias {
    /// The constant factor.
    pub units: f32,
    /// The slope factor.
    pub slope: f32,
}

impl Bias {
    /// A bias written `<units>,<slope>` (the slope may be left out: 0). `None` for a text that is not one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(',');
        let units = parts.next()?.trim().parse::<f32>().ok()?;
        let slope = match parts.next() {
            None => 0.0,
            Some(s) => s.trim().parse::<f32>().ok()?,
        };
        (parts.next().is_none() && units.is_finite() && slope.is_finite()).then_some(Self { units, slope })
    }

    fn is_none(self) -> bool {
        self.units == 0.0 && self.slope == 0.0
    }
}

/// The settings that make the hooks, read.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawSettings {
    /// The tree-shadow mask's history share, in percent (0 off, at most 95).
    pub mask_blend: i64,
    /// The bound on its history, a (2r+1)^2 neighbourhood (0: unbounded, at most 4).
    pub mask_radius: i64,
    /// The characters' bias as written (`<units>,<slope>`; units 0 or less: the game's alone).
    pub character_bias: String,
    /// The sun's bias as written (empty: [`SUN_BIAS_WIDE`] past [`SUN_WIDE_PAST`]; `0,0`: the game's alone).
    pub sun_bias: String,
}

impl Default for DrawSettings {
    fn default() -> Self {
        Self { mask_blend: 0, mask_radius: 0, character_bias: "250000,0".into(), sun_bias: String::new() }
    }
}

/// One hook the mod makes.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// `gfx.programs.blendHistory(program, options)`.
    History {
        /// The program.
        program: &'static str,
        /// Its options.
        options: Value,
    },
    /// `gfx.programs.overridePipeline(options)`.
    Pipeline(Value),
}

fn square_depth(min_side: Option<u32>, max_side: Option<u32>) -> Value {
    let mut t = json!({ "colors": 0, "depth": true, "square": true });
    if let Some(n) = min_side {
        t["minSide"] = json!(n);
    }
    if let Some(n) = max_side {
        t["maxSide"] = json!(n);
    }
    t
}

fn pipeline(target: Value, b: Bias) -> Request {
    Request::Pipeline(json!({ "target": target, "depthBias": { "constant": b.units, "slope": b.slope } }))
}

/// The hooks for the settings, and a line for the log for each setting it could not read (that one's default kept).
/// One owner for each bias: the renderer adds none of its own.
#[must_use]
pub fn requests(s: &DrawSettings) -> (Vec<Request>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    if s.mask_blend > 0 {
        let weight = f64::from(u8::try_from(s.mask_blend.min(95)).unwrap_or(95)) / 100.0;
        let radius = s.mask_radius.clamp(0, 4);
        out.push(Request::History {
            program: TREE_MASK,
            options: json!({ "weight": weight, "radius": radius, "channels": TREE_MASK_CHANNELS }),
        });
    }
    let character = Bias::parse(&s.character_bias).unwrap_or_else(|| {
        notes.push(format!(
            "shadows: the characters' shadow bias {:?} is not <units>,<slope>: 250000,0",
            s.character_bias
        ));
        CHARACTER_BIAS
    });
    if character.units > 0.0 {
        out.push(pipeline(square_depth(None, Some(CHARACTER_MAP_MAX)), character));
    }
    let sun = if s.sun_bias.trim().is_empty() {
        None
    } else {
        Bias::parse(&s.sun_bias).or_else(|| {
            notes.push(format!("shadows: the sun's shadow bias {:?} is not <units>,<slope>: the default", s.sun_bias));
            None
        })
    };
    match sun {
        None => out.push(pipeline(square_depth(Some(SUN_WIDE_PAST + 1), None), SUN_BIAS_WIDE)),
        Some(b) if !b.is_none() => out.push(pipeline(square_depth(Some(CHARACTER_MAP_MAX + 1), None), b)),
        Some(_) => {}
    }
    (out, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(r: &Request) -> &Value {
        match r {
            Request::Pipeline(v) => &v["target"],
            Request::History { .. } => panic!("{r:?}"),
        }
    }

    #[test]
    fn the_manifests_defaults_are_the_draw_settings_defaults() {
        use api::manifest::file::to_value;
        let m = to_value(include_bytes!("../mod.toml")).unwrap();
        let default = |id: &str| {
            m["settings"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("{id}"))["default"]
                .clone()
        };
        let d = DrawSettings::default();
        assert_eq!(default(crate::MASK_BLEND), json!(d.mask_blend));
        assert_eq!(default(crate::MASK_RADIUS), json!(d.mask_radius));
        assert_eq!(default(crate::CHARACTER_BIAS), json!(d.character_bias));
        assert_eq!(default(crate::SUN_BIAS), json!(d.sun_bias));
    }

    #[test]
    fn a_bias_is_units_and_a_slope() {
        assert_eq!(Bias::parse("250000,0"), Some(Bias { units: 250_000.0, slope: 0.0 }));
        assert_eq!(Bias::parse(" 3 , 4 "), Some(Bias { units: 3.0, slope: 4.0 }));
        assert_eq!(Bias::parse("5"), Some(Bias { units: 5.0, slope: 0.0 }));
        for bad in ["", ",", "a,b", "1,2,3", "inf,0", "1,"] {
            assert_eq!(Bias::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn by_default_the_characters_maps_and_the_wide_sun_maps_are_biased_and_the_mask_is_not_blended() {
        let (r, notes) = requests(&DrawSettings::default());
        assert!(notes.is_empty());
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!(
            r[0],
            Request::Pipeline(json!({
                "target": { "colors": 0, "depth": true, "square": true, "maxSide": 768 },
                "depthBias": { "constant": 250_000.0, "slope": 0.0 },
            }))
        );
        assert_eq!(
            r[1],
            Request::Pipeline(json!({
                "target": { "colors": 0, "depth": true, "square": true, "minSide": 4097 },
                "depthBias": { "constant": 3.0, "slope": 4.0 },
            })),
            "the renderer's old default: 3,4 on a sun map past 4096 only"
        );
    }

    #[test]
    fn a_sun_bias_set_is_on_every_cascade_and_zero_is_none() {
        let s = DrawSettings { sun_bias: "1.5,2".into(), ..DrawSettings::default() };
        let (r, _) = requests(&s);
        assert_eq!(r.len(), 2);
        assert_eq!(target(&r[1]), &json!({ "colors": 0, "depth": true, "square": true, "minSide": 769 }));
        assert_eq!(r[1], pipeline(square_depth(Some(769), None), Bias { units: 1.5, slope: 2.0 }));
        let (r, _) = requests(&DrawSettings { sun_bias: "0,0".into(), ..DrawSettings::default() });
        assert_eq!(r.len(), 1, "0,0: the game's bias alone, on every cascade");
        assert_eq!(target(&r[0])["maxSide"], json!(768));
    }

    #[test]
    fn the_character_bias_off_and_a_bad_text_kept_at_its_default() {
        let (r, _) = requests(&DrawSettings { character_bias: "0".into(), ..DrawSettings::default() });
        assert_eq!(r.len(), 1);
        assert_eq!(target(&r[0])["minSide"], json!(4097));
        let (r, notes) = requests(&DrawSettings { character_bias: "lots".into(), ..DrawSettings::default() });
        assert_eq!(r.len(), 2);
        assert_eq!(notes.len(), 1);
        assert_eq!(r[0], pipeline(square_depth(None, Some(768)), CHARACTER_BIAS));
    }

    #[test]
    fn the_shapes_never_overlap_so_no_map_is_biased_twice() {
        for sun in ["", "2,2"] {
            let (r, _) = requests(&DrawSettings { sun_bias: sun.into(), ..DrawSettings::default() });
            let side = |t: &Value, k: &str| t[k].as_u64();
            let (c, s) = (target(&r[0]), target(&r[1]));
            assert!(side(c, "maxSide").unwrap() < side(s, "minSide").unwrap(), "{sun:?}");
        }
    }

    #[test]
    fn the_mask_blend_is_a_history_on_the_tree_shadow_pass_g_and_b() {
        let s = DrawSettings { mask_blend: 85, mask_radius: 2, ..DrawSettings::default() };
        let (r, _) = requests(&s);
        assert_eq!(
            r[0],
            Request::History { program: TREE_MASK, options: json!({ "weight": 0.85, "radius": 2, "channels": "gb" }) }
        );
        let (r, _) = requests(&DrawSettings { mask_blend: 400, mask_radius: 9, ..DrawSettings::default() });
        assert_eq!(
            r[0],
            Request::History { program: TREE_MASK, options: json!({ "weight": 0.95, "radius": 4, "channels": "gb" }) }
        );
    }
}
