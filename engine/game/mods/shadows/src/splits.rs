//! The sun's cascade splits moved (issue 2274; `hos_shadow_fit_splits`, at the hook site `shadow.fitSplits`).
//!
//! Cascade 0 ends at 15 m at 16:9 and narrower, 12 m at 32:9 and wider, along the picture's shape between
//! ([`crate::wide::split0`]: 13.97 m at 3440 x 1440), and cascade 1 at 45 m along the view, where the game's Overworld
//! Field ends them at 10.8 m and 33.3 m (the far plane 160 m). With the game's, the far cascades' texels grow faster
//! than the view needs and the middle distance came out coarse and flickering; the nearest cascade, larger on Highest
//! ([`crate::wide`]), takes a little more, less on a wider view. `HOS_SHADOW_SPLITS=<c0 far>,<c1 far>` in metres moves
//! them elsewhere (empty for this default, 0 for the game's); `HOS_SHADOW_SPLITS=0` (or off) keeps the game's splits.
//!
//! The game's splits are an area's lighting parameters, copied every frame into the sun's view (its array at
//! view+0x330: the near plane, the splits, the far plane, one a cascade apart; the overlap of two cascades at
//! view+0x378, a metre each in Overworld Field) and read from there by one function alone, the cascade fit
//! (main+0x712f40). It gives each cascade its slice: cascade 0 from split 0 to split 1 + overlap 0, cascade k from
//! split k - overlap k to split k+1 + overlap k (the last to the far plane). Those become the slice's near and far
//! (cascade+0x144, +0x154), and from them the slice's frustum, its box, its projection, its texture matrix and the
//! constants the scene's passes sample the maps with: no other code reads the split parameters or the view's array.
//! The hook is at that function's start (main+0x712f68, x19 the view), before it reads the array: it writes split 1
//! so cascade 0 ends at the first value and split 2 so cascade 1 ends at the second, the overlaps as the game has
//! them, so every value made from the slices follows the moved splits. The game's values are kept apart from the ones
//! written here (a value read back that is the one written last is still the game's last), and splits that would not
//! leave each cascade's slice nearer and shorter than the next one's (an area with a nearer far plane) keep the
//! game's, with a line in the log.

use game_core::mem;

use crate::{hooks, layout, wide};

/// The cascades the sun's view can have (view+0x388: 3 in Overworld Field).
pub const MAX: usize = 4;

/// One value of `HOS_SHADOW_SPLITS` up to a comma or the end: `Ok(None)` when empty (the default), `Ok(Some(0.0))`
/// for the game's, `Err` when it is not a number from 1 to 1000 (or 0).
fn value(s: &str) -> Result<Option<f64>, ()> {
    let t = s.trim_matches(' ');
    if t.is_empty() {
        return Ok(None);
    }
    let v: f64 = t.parse().map_err(|_| ())?;
    if v == 0.0 || (1.0..=1000.0).contains(&v) { Ok(Some(v)) } else { Err(()) }
}

/// Where cascades 0 and 1 end (0 for the game's) from `HOS_SHADOW_SPLITS`'s text and the picture `(w, h)`, and the
/// line to log once.
#[must_use]
pub fn wanted(text: Option<&str>, picture: (u32, u32)) -> ([f64; 2], String) {
    let d = [wide::split0(picture.0, picture.1), wide::SPLIT1];
    let mut want = d;
    let mut bad = None;
    match text {
        Some("0" | "off" | "false" | "no") => want = [0.0, 0.0],
        Some(e) if !e.is_empty() => {
            let mut parts = e.splitn(2, ',');
            let a = value(parts.next().unwrap_or(""));
            let b = parts.next().map_or(Ok(None), value);
            match (a, b) {
                (Ok(a), Ok(b)) => {
                    let (c0, c1) = (a.unwrap_or(d[0]), b.unwrap_or(d[1]));
                    if c0 > 0.0 && c1 > 0.0 && c1 <= c0 {
                        bad = Some(e);
                    } else {
                        want = [c0, c1];
                    }
                }
                _ => bad = Some(e),
            }
        }
        _ => {}
    }
    let at = |v: f64| if v > 0.0 { format!("{v:.2} m") } else { "the game's end".to_owned() };
    let mut line = format!(
        "shadow: the sun's cascade 0 ends at {}, cascade 1 at {}, the overlaps the game's{}",
        at(want[0]),
        at(want[1]),
        if text.is_some_and(|e| !e.is_empty()) { " (HOS_SHADOW_SPLITS)" } else { "" }
    );
    if let Some(e) = bad {
        line = format!(
            "shadow: HOS_SHADOW_SPLITS={e} is not <cascade 0's far end>,<cascade 1's far end> in metres (1 to 1000, 0 \
             for the game's, the second beyond the first): the default\n{line}"
        );
    }
    (want, line)
}

/// The slices the fit makes from splits `s` (`n + 1` of them) and overlaps `o` (`n`), as main+0x712f40 does: each
/// cascade's `(near, far)`.
#[must_use]
pub fn slices(s: &[f32], o: &[f32], n: usize) -> Vec<(f32, f32)> {
    (0..n).map(|k| (if k == 0 { s[0] } else { s[k] - o[k] }, if k == n - 1 { s[n] } else { s[k + 1] + o[k] })).collect()
}

/// What the split hook keeps between fits.
#[derive(Debug, Clone, Default)]
pub struct SplitFit {
    /// Cascade 0's and cascade 1's far ends asked for; 0 for the game's.
    want: [f64; 2],
    /// The game's splits as last seen.
    game: [f32; MAX + 1],
    /// The values the hook wrote last ...
    put: [f32; MAX + 1],
    /// ... bit k: `put[k]` holds a value written at k.
    put_ok: u32,
    /// The splits were refused once (logged).
    refused: bool,
    /// The game's cascade count as last seen (for live `HOS_P2_SHADOW_CASCADES` restore).
    game_cascades: u32,
    /// The cascade count this hook last wrote (0 when not overriding).
    put_cascades: u32,
    /// Last logged `HOS_P2_SHADOW_CASCADES` value.
    logged_cascades: u32,
}

impl SplitFit {
    /// Cascades 0 and 1 to end at `want` (from [`wanted`]).
    #[must_use]
    pub fn new(want: [f64; 2]) -> Self {
        Self { want, ..Self::default() }
    }

    /// Whether any split is moved.
    #[must_use]
    pub fn on(&self) -> bool {
        self.want.iter().any(|&w| w > 0.0)
    }

    /// At the cascade fit's start, `view` its view: the moved splits written into the sun's view's array. The line to
    /// log, the first time they are refused.
    pub fn fit(&mut self, view: u64) -> Option<String> {
        let mut dummy_w8 = 0u32;
        self.fit_with_cascades(view, 0, &mut dummy_w8)
    }

    /// Like [`fit`], also applying live `HOS_P2_SHADOW_CASCADES` (`want_cascades`: 0 = restore game's, 1..=MAX = cap)
    /// to both `VIEW_CASCADES` (`view+0x250`) and the already-loaded `w8` register.
    pub fn fit_with_cascades(&mut self, view: u64, want_cascades: u32, w8: &mut u32) -> Option<String> {
        let cascades_active = want_cascades > 0 || self.put_cascades != 0;
        if (!self.on() && !cascades_active) || view == 0 || hooks::sun_view() != Some(view) {
            return None;
        }
        let mut note = None;
        if cascades_active {
            if let Some(cur) = layout::VIEW_CASCADES.read(view) {
                if self.put_cascades == 0 || cur != self.put_cascades {
                    self.game_cascades = cur;
                }
                let held = layout::VIEW_CASCADES_HELD.read(view).unwrap_or(cur);
                let target = if want_cascades > 0 {
                    want_cascades.clamp(1, MAX as u32).min(self.game_cascades.max(1)).min(held.max(1))
                } else {
                    self.game_cascades
                };
                if target != cur && layout::VIEW_CASCADES.write(view, target) {
                    self.put_cascades = if want_cascades > 0 { target } else { 0 };
                } else if want_cascades == 0 {
                    self.put_cascades = 0;
                }
                if *w8 != 0 {
                    *w8 = target;
                }
                if self.logged_cascades != want_cascades {
                    self.logged_cascades = want_cascades;
                    note = Some(format!(
                        "shadow: HOS_P2_SHADOW_CASCADES={} (applied {}, game {})",
                        want_cascades, target, self.game_cascades
                    ));
                }
            }
        }
        if !self.on() {
            return note;
        }
        let asked = layout::VIEW_CASCADES.read(view)?.cast_signed().max(1); // (the game's clamp, main+0x712f6c)
        let n = usize::try_from(asked.min(layout::VIEW_CASCADES_HELD.read(view)?.cast_signed())).ok()?;
        let sa = layout::VIEW_SPLITS.read_ptr(view)?;
        let oa = layout::VIEW_OVERLAPS.read_ptr(view)?;
        if !(2..=MAX).contains(&n) {
            return None;
        }
        let mut s = [0f32; MAX + 1];
        let mut o = [0f32; MAX];
        for (k, v) in s.iter_mut().enumerate().take(n + 1) {
            *v = mem::read::<f32>(sa, 4 * k as u64)?;
            if self.put_ok >> k & 1 == 0 || *v != self.put[k] {
                self.game[k] = *v; // (the game's, new)
            }
        }
        for (k, v) in o.iter_mut().enumerate().take(n) {
            *v = mem::read::<f32>(oa, 4 * k as u64)?;
        }
        let mut want = self.game;
        for j in 0..2 {
            if j + 1 < n && self.want[j] > 0.0 {
                #[allow(clippy::cast_possible_truncation, reason = "the game's splits are floats")]
                {
                    want[j + 1] = (self.want[j] - f64::from(o[j])) as f32; // (cascade j ends at the value)
                }
            }
        }
        let sl = slices(&want, &o, n);
        let ok = sl.iter().enumerate().all(|(k, &(lo, hi))| {
            lo < hi
                && (k == 0 || {
                    let (plo, phi) = sl[k - 1];
                    lo > plo && hi > phi && lo < phi + 1e-3
                })
        });
        if !ok {
            if !self.refused {
                self.refused = true;
                note = Some(format!(
                    "shadow: the moved cascade splits would leave a slice empty or out of order with the game's far \
                     plane {:.2} m and overlaps {:.2} m: the game's splits here",
                    s[n], o[0]
                ));
            }
            want = self.game;
        }
        for k in 1..n {
            if want[k] != s[k] && mem::write::<f32>(sa, 4 * k as u64, want[k]) {
                self.put[k] = want[k];
                self.put_ok |= 1 << k;
            }
        }
        note
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn the_switch_reads_as_the_c_did() {
        let p169 = (0, 0);
        assert_eq!(wanted(None, p169).0, [15.0, 45.0]);
        assert_eq!(wanted(None, (1920, 1080)).0, [15.0, 45.0]);
        assert_eq!(wanted(None, (5120, 1440)).0, [12.0, 45.0]);
        assert!((wanted(None, (3440, 1440)).0[0] - 13.968_75).abs() < 1e-9);
        assert_eq!(wanted(Some(",50"), (5120, 1440)).0, [12.0, 50.0]);
        assert_eq!(wanted(Some(""), p169).0, [15.0, 45.0]);
        for off in ["0", "off", "0,0"] {
            assert_eq!(wanted(Some(off), p169).0, [0.0, 0.0], "{off}");
        }
        assert_eq!(wanted(Some("12,60"), p169).0, [12.0, 60.0]);
        assert_eq!(wanted(Some(" 14 , "), p169).0, [14.0, 45.0]);
        assert_eq!(wanted(Some("14"), p169).0, [14.0, 45.0]);
        assert_eq!(wanted(Some("0,50"), p169).0, [0.0, 50.0]);
        for bad in ["60,12", "twelve", "12;60", "0.5,60"] {
            let (w, line) = wanted(Some(bad), p169);
            assert_eq!(w, [15.0, 45.0], "{bad}: the default");
            assert!(line.contains("is not"), "{bad}: {line}");
        }
    }

    const SCENE: u64 = 0x9000_0000;
    const RENDERER: u64 = 0x9000_0400;
    const SUN: u64 = 0x9000_1000;
    const STATE: u64 = 0x9000_2000;
    const VIEW: u64 = 0x9000_3000;
    const SPLITS: u64 = 0x9000_6000;
    const OVERLAPS: u64 = 0x9000_6100;
    const OTHER: u64 = 0x9000_7000;

    fn putf(a: u64, v: f32) {
        fake::write_u32(a, v.to_bits());
    }

    fn getf(a: u64) -> f32 {
        let b = fake::read(a, 4);
        f32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    /// The sun's chain, and `view` with `n` cascades on `g`'s splits (overlaps a metre each).
    fn scene(view: u64, g: &[f32]) -> usize {
        fake::reset();
        fake::map(layout::SCENE_SLOT & !0xfff, 0x1000);
        fake::map(SCENE, 0x8000);
        fake::write_u64(layout::SCENE_SLOT, SCENE);
        fake::write_u64(SCENE, layout::SCENE_VTABLE);
        fake::write_u64(SCENE + layout::SCENE_RENDERER.offset(), RENDERER);
        fake::write_u64(RENDERER, layout::RENDERER_VTABLE);
        fake::write_u64(RENDERER + layout::RENDERER_SUN.offset(), SUN);
        fake::write_u64(SUN, layout::SUN_SHADOW_VTABLE);
        fake::write_u64(SUN + layout::SUN_STATE.offset(), STATE);
        fake::write_u64(STATE + layout::STATE_VIEW.offset(), VIEW);
        let n = g.len() - 1;
        let n32 = u32::try_from(n).unwrap();
        fake::write_u32(view + layout::VIEW_CASCADES.offset(), n32);
        fake::write_u32(view + layout::VIEW_CASCADES_HELD.offset(), n32);
        fake::write_u64(view + layout::VIEW_SPLITS.offset(), SPLITS);
        fake::write_u64(view + layout::VIEW_OVERLAPS.offset(), OVERLAPS);
        for k in 0..n {
            putf(OVERLAPS + 4 * k as u64, 1.0);
        }
        n
    }

    fn game_writes(g: &[f32]) {
        for (k, v) in g.iter().enumerate() {
            putf(SPLITS + 4 * k as u64, *v);
        }
    }

    fn now(n: usize) -> Vec<(f32, f32)> {
        let s: Vec<f32> = (0..=n).map(|k| getf(SPLITS + 4 * k as u64)).collect();
        let o: Vec<f32> = (0..n).map(|k| getf(OVERLAPS + 4 * k as u64)).collect();
        slices(&s, &o, n)
    }

    const GAME3: [f32; 4] = [0.1, 9.8, 32.3, 160.0];

    #[test]
    fn cascades_0_and_1_end_where_asked_every_frame() {
        let n = scene(VIEW, &GAME3);
        let mut f = SplitFit::new([15.0, 45.0]);
        for frame in 0..240 {
            if frame < 120 {
                game_writes(&GAME3); // (the game's copy every frame, then none: the array kept)
            }
            assert_eq!(f.fit(VIEW), None);
            let sl = now(n);
            assert_eq!(getf(SPLITS), GAME3[0], "the near plane the game's");
            assert_eq!(getf(SPLITS + 12), GAME3[3], "the far plane the game's");
            assert!((sl[0].1 - 15.0).abs() < 1e-4, "{sl:?}");
            assert!((sl[1].1 - 45.0).abs() < 1e-4, "{sl:?}");
            for k in 1..n {
                assert!(sl[k].0 > sl[k - 1].0 && sl[k].0 < sl[k - 1].1 && sl[k].1 > sl[k - 1].1, "{sl:?}");
            }
            assert!(((sl[0].1 - sl[1].0) - 2.0).abs() < 1e-4, "the game's overlap");
        }
    }

    #[test]
    fn a_split_not_asked_for_follows_the_game() {
        let n = scene(VIEW, &GAME3);
        let mut f = SplitFit::new([12.0, 0.0]);
        game_writes(&GAME3);
        f.fit(VIEW);
        assert!((now(n)[1].1 - 33.3).abs() < 1e-4);
        putf(SPLITS + 8, 40.0); // (the game's split 2 changes)
        f.fit(VIEW);
        let sl = now(n);
        assert!((sl[0].1 - 12.0).abs() < 1e-4);
        assert!((sl[1].1 - 41.0).abs() < 1e-4, "{sl:?}");
    }

    #[test]
    fn a_two_cascade_view_moves_its_one_split() {
        let g = [0.1, 9.8, 160.0];
        let n = scene(VIEW, &g);
        game_writes(&g);
        SplitFit::new([12.0, 60.0]).fit(VIEW);
        let sl = now(n);
        assert!((sl[0].1 - 12.0).abs() < 1e-4);
        assert_eq!(sl[1].1, 160.0);
    }

    #[test]
    fn other_views_off_and_refused_splits_keep_the_games() {
        for (view, want) in [(OTHER, [12.0, 60.0]), (VIEW, [0.0, 0.0])] {
            scene(view, &GAME3);
            game_writes(&GAME3);
            assert_eq!(SplitFit::new(want).fit(view), None);
            for (k, v) in GAME3.iter().enumerate() {
                assert_eq!(getf(SPLITS + 4 * k as u64), *v);
            }
        }
        for want in [[12.0, 170.0], [40.0, 0.0]] {
            scene(VIEW, &GAME3);
            game_writes(&GAME3);
            let mut f = SplitFit::new(want);
            assert!(f.fit(VIEW).is_some_and(|l| l.contains("the game's splits here")), "{want:?}");
            assert_eq!(f.fit(VIEW), None, "logged once");
            for (k, v) in GAME3.iter().enumerate() {
                assert_eq!(getf(SPLITS + 4 * k as u64), *v, "{want:?}");
            }
        }
    }

    #[test]
    fn p2_shadow_cascades_overrides_and_restores_live() {
        scene(VIEW, &GAME3);
        game_writes(&GAME3);
        let mut f = SplitFit::new([0.0, 0.0]);
        let mut w8 = 3u32;
        assert_eq!(f.fit_with_cascades(VIEW, 0, &mut w8), None);
        assert_eq!(layout::VIEW_CASCADES.read(VIEW), Some(3));
        assert_eq!(w8, 3);
        // Live flip 0 -> 2: writes 2 to VIEW_CASCADES and w8
        let note = f.fit_with_cascades(VIEW, 2, &mut w8);
        assert!(note.is_some_and(|l| l.contains("HOS_P2_SHADOW_CASCADES=2")));
        assert_eq!(layout::VIEW_CASCADES.read(VIEW), Some(2));
        assert_eq!(w8, 2);
        // Live flip 2 -> 0: restores game's 3 to VIEW_CASCADES and w8
        let note = f.fit_with_cascades(VIEW, 0, &mut w8);
        assert!(note.is_some_and(|l| l.contains("HOS_P2_SHADOW_CASCADES=0")));
        assert_eq!(layout::VIEW_CASCADES.read(VIEW), Some(3));
        assert_eq!(w8, 3);
    }
}
