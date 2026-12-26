//! The game's own sound groups as the mods change them (`audio_groups.c`, ported): a gain for each group (its music,
//! its effects, its voices), faded to what the claim holder asks, and the music held down while any mod's duck stands.
//!
//! Each gain has where the mixer is (`cur`), where it goes (`want`) and the step it goes by a sample, so a fade is
//! linear in gain and takes the time it was given; a fade of 0 takes one audio frame (5 ms), so it does not click. The
//! ducks hold the music at the lowest gain of those standing: when that falls, the music goes down to it over that
//! duck's attack; when it rises (the duck under it gone), back up over the gone duck's release. Everything moves only
//! by the frame ([`Groups::frame`], the mixer thread).

/// The game's groups: music, effects, voices.
pub const GROUPS: usize = 3;
/// The music's group.
pub const MUSIC: usize = 0;
/// Ducks standing at once, every mod's.
pub const DUCKS: usize = 32;
/// Seconds a fade, an attack or a release may take.
pub const FADE_MAX: f64 = 30.0;

const RATE: f64 = 48_000.0;
/// A fade of 0: within the next audio frame (240 samples).
const FRAME_S: f64 = 240.0 / RATE;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Gain {
    cur: f64,
    want: f64,
    step: f64,
}

impl Gain {
    const ONE: Self = Self { cur: 1.0, want: 1.0, step: 0.0 };

    /// Toward `want` over `seconds`.
    fn aim(&mut self, want: f64, seconds: f64) {
        let t = if seconds > 0.0 { seconds.min(FADE_MAX) } else { FRAME_S };
        self.want = want;
        self.step = (want - self.cur).abs() / (t * RATE);
    }

    /// Moved on by `frames` samples.
    fn advance(&mut self, frames: usize) {
        let d = self.step * frames as f64;
        if self.cur < self.want {
            self.cur = (self.cur + d).min(self.want);
        } else if self.cur > self.want {
            self.cur = (self.cur - d).max(self.want);
        }
    }

    fn at_one(&self) -> bool {
        self.cur == 1.0 && self.want == 1.0
    }
}

#[derive(Debug, Clone, Copy)]
struct Duck {
    gain: f64,
    release: f64,
}

/// The groups' gains and the ducks standing.
#[derive(Debug, Clone)]
pub struct Groups {
    groups: [Gain; GROUPS],
    duck: Gain,
    ducks: [Option<Duck>; DUCKS],
    /// A group not at 1 or moving, or a duck standing or the music coming back.
    active: bool,
}

impl Default for Groups {
    fn default() -> Self {
        Self { groups: [Gain::ONE; GROUPS], duck: Gain::ONE, ducks: [None; DUCKS], active: false }
    }
}

fn clamp01(v: f64) -> f64 {
    if v >= 0.0 { v.min(1.0) } else { 0.0 }
}

impl Groups {
    /// Whether a frame has anything to do.
    #[must_use]
    pub fn active(&self) -> bool {
        self.active
    }

    /// A group's gain (0 to 1) from now, reached over `fade` seconds (0: within the next audio frame).
    pub fn set(&mut self, group: usize, gain: f64, fade: f64) {
        if let Some(g) = self.groups.get_mut(group) {
            g.aim(clamp01(gain), fade);
            self.active = true;
        }
    }

    /// The gain a group is asked to be at (1 at the start).
    #[must_use]
    pub fn target(&self, group: usize) -> f64 {
        self.groups.get(group).map_or(1.0, |g| g.want)
    }

    /// The ducks' gain on the music now: the lowest standing, 1 with none.
    fn ducks_want(&self) -> f64 {
        self.ducks.iter().flatten().map(|d| d.gain).fold(1.0, f64::min)
    }

    /// A duck: the music held at `gain` while it stands, reached over `attack` seconds; its id (from 1), `None` when
    /// [`DUCKS`] stand already. The music comes back over `release` once the last duck under it goes.
    pub fn duck_add(&mut self, gain: f64, attack: f64, release: f64) -> Option<u32> {
        let i = self.ducks.iter().position(Option::is_none)?;
        self.ducks[i] = Some(Duck { gain: clamp01(gain), release });
        let w = self.ducks_want();
        // (lower than the music is held at: down over this one's attack)
        if w < self.duck.want {
            self.duck.aim(w, attack);
            self.active = true;
        }
        u32::try_from(i + 1).ok()
    }

    /// A duck gone (nothing for an id that is not standing).
    pub fn duck_remove(&mut self, id: u32) {
        let Some(slot) = (id as usize).checked_sub(1).and_then(|i| self.ducks.get_mut(i)) else { return };
        let Some(d) = slot.take() else { return };
        let w = self.ducks_want();
        // (it was the lowest: up to the next over its release)
        if w > self.duck.want {
            self.duck.aim(w, d.release);
            self.active = true;
        }
    }

    /// An audio frame of `frames` samples: each group's gain at its start and at its end (the music's with the ducks
    /// in it), the fades and the ducks moved on by it. `None` (nothing moved) when every group is at 1 and stays.
    pub fn frame(&mut self, frames: usize) -> Option<([f32; GROUPS], [f32; GROUPS])> {
        if !self.active {
            return None;
        }
        let mut start = [0f32; GROUPS];
        let mut end = [0f32; GROUPS];
        for (g, s) in start.iter_mut().enumerate() {
            let duck = if g == MUSIC { self.duck.cur } else { 1.0 };
            *s = (self.groups[g].cur * duck) as f32;
        }
        let mut rest = true;
        for (g, e) in end.iter_mut().enumerate() {
            self.groups[g].advance(frames);
            *e = self.groups[g].cur as f32;
            rest &= self.groups[g].at_one();
        }
        self.duck.advance(frames);
        end[MUSIC] = (self.groups[MUSIC].cur * self.duck.cur) as f32;
        rest &= self.duck.at_one() && self.ducks.iter().all(Option::is_none);
        if rest {
            // (at rest: the next frame is nothing)
            self.active = false;
        }
        Some((start, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_rest_a_frame_is_nothing() {
        assert!(Groups::default().frame(240).is_none());
    }

    #[test]
    fn a_fade_of_nothing_takes_one_frame() {
        let mut g = Groups::default();
        g.set(1, 0.5, 0.0);
        let (s, e) = g.frame(240).unwrap();
        assert_eq!(s[1], 1.0);
        assert!((e[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_fade_is_linear_over_its_time() {
        let mut g = Groups::default();
        g.set(2, 0.0, 1.0);
        let (_, e) = g.frame(24_000).unwrap();
        assert!((e[2] - 0.5).abs() < 1e-6, "half way at half its time");
        g.set(2, 1.0, 0.0);
        g.frame(240);
        g.frame(240);
        assert!(g.frame(240).is_none(), "back at 1: at rest");
    }

    #[test]
    fn the_lowest_duck_holds_the_music_and_its_release_brings_it_back() {
        let mut g = Groups::default();
        let a = g.duck_add(0.5, 0.0, 1.0).unwrap();
        let b = g.duck_add(0.25, 0.0, 2.0).unwrap();
        g.frame(240);
        let (_, e) = g.frame(240).unwrap();
        assert!((e[MUSIC] - 0.25).abs() < 1e-6);
        assert_eq!(e[1], 1.0, "the effects are not ducked");
        g.duck_remove(b);
        // (up to the next lowest, 0.5, over b's release: 2 s for 0.25)
        let (_, e) = g.frame(48_000).unwrap();
        assert!((e[MUSIC] - 0.375).abs() < 1e-6, "{}", e[MUSIC]);
        g.duck_remove(a);
        g.duck_remove(a);
        g.frame(96_000);
        assert!(g.frame(240).is_none());
    }

    #[test]
    fn no_more_than_the_ducks_stand() {
        let mut g = Groups::default();
        for _ in 0..DUCKS {
            assert!(g.duck_add(0.5, 0.1, 0.1).is_some());
        }
        assert!(g.duck_add(0.5, 0.1, 0.1).is_none());
    }
}
