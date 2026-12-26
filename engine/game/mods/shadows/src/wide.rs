//! The sun's shadow cascades on a picture wider than 16:9 (issue 2274): the one place their sizes are decided. The
//! render targets' pool (`host/nn_applet.c`) asks [`res_wide`] and [`ResSwitch::parse`] through `longshot-game`'s
//! `game_shadow_res_wide` and `game_shadow_res_switch` (`host/shadow_res.h`) for the room it gives, and the cascade
//! hook draws at the size the pool says it has room for (`hos_shadow_res_granted`).
//!
//! The game fits each cascade around its slice of the view, and its view is wider at the sides on a picture wider than
//! 16:9: the nearest cascade covers more ground with the same texels, and its shadows came out coarse and flickering,
//! worst at 32:9. On Highest the size is the game's 3072 at 16:9 and narrower, as on main: 4096 there drew the same
//! shadows a little sharper for the GPU time and memory of a third more texels a side. Past 16:9 it grows with the
//! picture's shape: 4096 x (shape / 16:9)^0.3219 (the power that makes 32:9 5120), rounded up to a multiple of 8, at
//! most 5120: 4512 at 3440 x 1440, 5120 at 32:9. The splits: cascade 1 ends at 45 m, and cascade 0 at 15 m at 16:9 and narrower, 12 m at
//! 32:9 and wider, along the shape in between (13.97 m at 3440 x 1440).

/// The game's highest size, Highest's with no room for more.
pub const RES_GAME: u32 = 3072;
/// Highest just past 16:9, where the wide sizes start (16:9 and narrower keep [`RES_GAME`]).
pub const RES_HIGHEST: u32 = 4096;
/// The most a wide picture's Highest takes, at 32:9.
pub const RES_WIDE: u32 = 5120;
/// Where cascade 1 ends by default, in metres.
pub const SPLIT1: f64 = 45.0;

/// `HOS_SHADOW_RES` (the pool reads it as `game_shadow_res_switch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResSwitch {
    /// Unset: the menu's sizes, Highest's grown with the picture when the pool has room.
    #[default]
    Menu,
    /// `0`, `off`, `false`, `no`: the menu's sizes, 3072 at most.
    Off,
    /// A size forced at every Shadow resolution (64 to 8192, rounded up to a multiple of 8).
    Forced(u32),
    /// Not understood: as unset, with a line in the log.
    Bad,
}

impl ResSwitch {
    /// The code the host's pool reads (`game_shadow_res_switch`): -1 off, the size forced, 0 the menu's.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            ResSwitch::Off => -1,
            ResSwitch::Forced(n) => i32::try_from(n).unwrap_or(0),
            ResSwitch::Menu | ResSwitch::Bad => 0,
        }
    }

    /// The switch's text read as the host reads it.
    #[must_use]
    pub fn parse(v: Option<&str>) -> Self {
        let Some(e) = v.filter(|e| !e.is_empty()) else { return ResSwitch::Menu };
        if matches!(e, "0" | "off" | "false" | "no") {
            return ResSwitch::Off;
        }
        match e.parse::<u32>() {
            Ok(n) if (64..=8192).contains(&n) => ResSwitch::Forced(n.div_ceil(8) * 8),
            _ => ResSwitch::Bad,
        }
    }

    /// The line the host logged for it, once (`None` when unset).
    #[must_use]
    pub fn log_line(self, text: &str) -> Option<String> {
        match self {
            ResSwitch::Menu => None,
            ResSwitch::Off => {
                Some("shadow: the sun's cascades keep the menu's sizes, 3072 at most (HOS_SHADOW_RES=0)".to_owned())
            }
            ResSwitch::Forced(n) => Some(format!("shadow: the sun's cascades are {n} texels a side (HOS_SHADOW_RES)")),
            ResSwitch::Bad => Some(format!(
                "shadow: HOS_SHADOW_RES={text} is not 0 or a size from 64 to 8192 texels: the menu's sizes"
            )),
        }
    }
}

/// A picture `w` x `h`'s shape over 16:9's: 1 for 16:9 within 1 %, narrower, or none known (0 x 0).
#[must_use]
pub fn shape(w: u32, h: u32) -> f64 {
    if w == 0 || h == 0 {
        return 1.0;
    }
    let s = f64::from(w) / f64::from(h) / (16.0 / 9.0);
    if s <= 1.01 { 1.0 } else { s }
}

/// Highest's size for a picture `w` x `h` (the pool reads it as `game_shadow_res_wide`).
#[must_use]
pub fn res_wide(w: u32, h: u32) -> u32 {
    let s = shape(w, h);
    if s <= 1.0 {
        return RES_GAME;
    }
    let power = 1.25f64.ln() / 2.0f64.ln(); // (5120 / 4096 at twice 16:9's width)
    let n = (f64::from(RES_HIGHEST) * s.powf(power) / 8.0).ceil();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to the sizes below")]
    let n = (n.min(f64::from(RES_WIDE)) as u32) * 8;
    n.clamp(RES_HIGHEST, RES_WIDE)
}

/// Where cascade 0 ends by default for a picture `w` x `h`, in metres: 15 at 16:9, 12 at 32:9,
/// linear in the shape between.
#[must_use]
pub fn split0(w: u32, h: u32) -> f64 {
    let s = shape(w, h);
    if s >= 2.0 { 12.0 } else { 15.0 - 3.0 * (s - 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highest_grows_with_the_pictures_shape() {
        assert_eq!(res_wide(0, 0), 3072);
        assert_eq!(res_wide(1920, 1080), 3072, "16:9: the game's, as on main");
        assert_eq!(res_wide(2560, 1440), 3072);
        assert_eq!(res_wide(1920, 1200), 3072, "narrower: 16:9's");
        assert_eq!(res_wide(1440, 1080), 3072);
        assert_eq!(res_wide(3440, 1440), 4512, "21:9");
        assert_eq!(res_wide(2560, 1080), 4496);
        assert_eq!(res_wide(5120, 1440), 5120, "32:9");
        assert_eq!(res_wide(3840, 1080), 5120);
        assert_eq!(res_wide(7680, 1440), 5120, "capped");
    }

    #[test]
    fn cascade_0_ends_nearer_on_a_wider_picture() {
        assert_eq!(split0(0, 0), 15.0);
        assert_eq!(split0(1920, 1080), 15.0);
        assert_eq!(split0(1440, 1080), 15.0);
        assert!((split0(3440, 1440) - 13.968_75).abs() < 1e-9);
        assert_eq!(split0(2560, 1080), 14.0);
        assert_eq!(split0(5120, 1440), 12.0);
        assert_eq!(split0(7680, 1440), 12.0);
        assert_eq!(SPLIT1, 45.0);
    }

    #[test]
    fn the_switch_reads_as_the_host_does() {
        assert_eq!(ResSwitch::parse(None), ResSwitch::Menu);
        assert_eq!(ResSwitch::parse(Some("")), ResSwitch::Menu);
        assert_eq!(ResSwitch::parse(Some("off")), ResSwitch::Off);
        assert_eq!(ResSwitch::parse(Some("0")), ResSwitch::Off);
        assert_eq!(ResSwitch::parse(Some("4100")), ResSwitch::Forced(4104));
        assert_eq!(ResSwitch::parse(Some("64")), ResSwitch::Forced(64));
        assert_eq!(ResSwitch::parse(Some("8192")), ResSwitch::Forced(8192));
        assert_eq!(ResSwitch::parse(Some("8193")), ResSwitch::Bad);
        assert_eq!(ResSwitch::parse(Some("4096x")), ResSwitch::Bad);
        assert_eq!(ResSwitch::parse(Some("big")), ResSwitch::Bad);
    }
}
