//! The mixers' filters (`host/audio_dsp.h`, the game's mixer's own, ported): a biquad, the audio EQ cookbook's low pass
//! for it, and the reverb, I3DL2's parameters run as a small feedback delay network (a pre-delay line feeding early
//! reflection taps, then 4 delay lines with a Hadamard feedback and high-frequency damping from the HF decay ratio).
//!
//! No state of their own: each caller keeps its filters' state and runs them on the mixer thread.

use std::f32::consts::PI as PI_F32;
use std::f64::consts::{FRAC_1_SQRT_2, PI};

/// The rate the reverb's times are counted at.
pub const RATE: u32 = 48_000;
/// The reverb's pre-delay line: 0.5 s.
pub const REV_PRE: usize = RATE as usize / 2;
/// Each late line, at most ~85 ms.
pub const REV_LINE: usize = 4096;

/// A biquad's coefficients: the numerator `b`, and the denominator's two, already negated (`a`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Biquad {
    /// The numerator.
    pub b: [f32; 3],
    /// The denominator's last two, negated (a one-pole low pass has `b0 = 1 - p`, `a1 = p`).
    pub a: [f32; 2],
}

impl Biquad {
    /// A low pass at `cutoff` Hz for a stream at `rate` Hz (the cookbook's LPF, Q 1/√2: flat below, -3 dB at the
    /// cutoff, -12 dB an octave above it). A cutoff past 0.45 × rate is held there; one under 1 Hz is 1 Hz.
    #[must_use]
    pub fn lowpass(cutoff: f64, rate: f64) -> Self {
        // (a NaN is 1 Hz too: max gives the other)
        let cutoff = cutoff.max(1.0).min(rate * 0.45);
        let w = 2.0 * PI * cutoff / rate;
        let (c, alpha) = (w.cos(), w.sin() / (2.0 * FRAC_1_SQRT_2));
        let a0 = 1.0 + alpha;
        let b0 = ((1.0 - c) / 2.0 / a0) as f32;
        Self { b: [b0, ((1.0 - c) / a0) as f32, b0], a: [(2.0 * c / a0) as f32, (-(1.0 - alpha) / a0) as f32] }
    }

    /// `samples` through the filter in place (transposed direct form II, as the console's DSP), `z` its two states. A
    /// state that is no longer finite is cleared, and the block silenced.
    pub fn run(&self, samples: &mut [f32], z: &mut [f32; 2]) {
        let [mut z0, mut z1] = *z;
        for s in samples.iter_mut() {
            let x = *s;
            let y = self.b[0] * x + z0;
            z0 = self.b[1] * x + self.a[0] * y + z1;
            z1 = self.b[2] * x + self.a[1] * y;
            *s = y;
        }
        if !z0.is_finite() || !z1.is_finite() {
            z0 = 0.0;
            z1 = 0.0;
            samples.fill(0.0);
        }
        *z = [z0, z1];
    }
}

/// A gain in millibels as a factor.
#[must_use]
pub fn mb_gain(mb: f32) -> f32 {
    10f32.powf(mb / 2000.0)
}

/// A reverb's parameters, as I3DL2's: gains in millibels (-10000 off), `hf_ratio`, `diffusion` and `density` in their
/// units, `hf_ref` in Hz, `dry` a gain, times in nanoseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ReverbParams {
    /// The wet sound's level, mB.
    pub room: f32,
    /// Its high frequencies' level, mB (kept as I3DL2's; not used by the network).
    pub room_hf: f32,
    /// The early reflections' level, mB.
    pub refl: f32,
    /// The late reverberation's level, mB.
    pub reverb: f32,
    /// The high frequencies' decay against the lows'.
    pub hf_ratio: f32,
    /// Diffusion, 0 to 100.
    pub diffusion: f32,
    /// Density, 0 to 100.
    pub density: f32,
    /// The high frequencies' reference, Hz.
    pub hf_ref: f32,
    /// The dry input's gain in the output.
    pub dry: f32,
    /// The decay time, ns.
    pub decay_ns: i64,
    /// The early reflections' delay, ns.
    pub refl_delay_ns: i64,
    /// The late reverberation's delay after them, ns.
    pub late_delay_ns: i64,
}

/// A reverb: its parameters and its lines, which start silent.
#[derive(Debug, Clone)]
pub struct Reverb {
    /// Its parameters, read at each block.
    pub params: ReverbParams,
    pre: Box<[f32]>,
    pre_pos: usize,
    line: [Box<[f32]>; 4],
    pos: [usize; 4],
    len: [usize; 4],
    lp: [f32; 4],
}

const BASE_LEN: [usize; 4] = [1559, 1617, 1491, 1422];
const ER_TAP: [usize; 6] = [113, 397, 709, 1013, 1301, 1663];
const ER_GAIN: [f32; 6] = [0.84, -0.71, 0.62, -0.52, 0.43, -0.35];

impl Reverb {
    /// A silent reverb with `params`.
    #[must_use]
    pub fn new(params: ReverbParams) -> Self {
        let line = || vec![0.0; REV_LINE].into_boxed_slice();
        Self {
            params,
            pre: vec![0.0; REV_PRE].into_boxed_slice(),
            pre_pos: 0,
            line: [line(), line(), line(), line()],
            pos: [0; 4],
            len: [0; 4],
            lp: [0.0; 4],
        }
    }

    /// Its lines silenced (its parameters kept): the next sound starts from silence.
    pub fn clear(&mut self) {
        self.pre.fill(0.0);
        for l in &mut self.line {
            l.fill(0.0);
        }
        self.pre_pos = 0;
        self.pos = [0; 4];
        self.len = [0; 4];
        self.lp = [0.0; 4];
    }

    /// `frames` frames of `input.len()` channels through it: the inputs (`None`: silence) mixed down to one, each
    /// output (`None`: not written) the dry input times `dry` and the wet sound. Each input and output slice holds at
    /// least `frames` samples.
    pub fn process(&mut self, input: &[Option<&[f32]>], output: &mut [Option<&mut [f32]>], frames: usize) {
        let p = self.params;
        let n = input.len().max(1);
        let density = if p.density > 0.0 { p.density / 100.0 } else { 1.0 };
        for ((&base, len), pos) in BASE_LEN.iter().zip(&mut self.len).zip(&mut self.pos) {
            let l = (base as f32 * (0.6 + 0.4 * density)) as i64;
            *len = l.clamp(64, REV_LINE as i64 - 1) as usize;
            if *pos >= *len {
                *pos = 0;
            }
        }
        let decay = if p.decay_ns > 0 { p.decay_ns as f32 / 1e9 } else { 1.5 };
        let hf_ratio = if p.hf_ratio > 0.05 { p.hf_ratio } else { 0.5 };
        let hf_ref = if p.hf_ref > 0.0 { p.hf_ref } else { 5000.0 };
        // (damping: a one-pole low pass whose cutoff falls with the HF decay ratio)
        let cutoff = (hf_ref * (0.5 + hf_ratio)).min(20_000.0);
        let damp = (-2.0 * PI_F32 * cutoff / RATE as f32).exp();
        let on = |mb: f32| if mb > -10_000.0 { mb_gain(mb) } else { 0.0 };
        let (room, refl, late) = (on(p.room), on(p.refl), on(p.reverb));
        // (the delays are any 64-bit time: clamped as doubles before they become indices, and from both sides)
        let pre_f = p.refl_delay_ns as f64 * f64::from(RATE) / 1e9;
        let late_f = p.late_delay_ns as f64 * f64::from(RATE) / 1e9;
        let half = (REV_PRE / 2 - 1) as f64;
        let pre_d = if pre_f > 0.0 { pre_f.min(half) as usize } else { 0 };
        let late_sum = pre_d as f64 + late_f.max(0.0);
        let late_d = late_sum.min((REV_PRE - 1) as f64) as usize;
        let g = self.len.map(|len| 10f32.powf(-3.0 * len as f32 / (RATE as f32 * decay)));
        let diff = if p.diffusion > 0.0 { (p.diffusion / 100.0).min(1.0) } else { 1.0 };
        for i in 0..frames {
            let mut x: f32 = input.iter().map(|c| c.map_or(0.0, |c| c[i])).sum();
            x /= n as f32;
            if !x.is_finite() {
                // (a NaN would stay in the feedback lines for good)
                x = 0.0;
            }
            self.pre[self.pre_pos] = x;
            let mut er = 0.0;
            for t in 0..6 {
                er += ER_GAIN[t] * self.pre[(self.pre_pos + 2 * REV_PRE - pre_d - ER_TAP[t]) % REV_PRE];
            }
            er *= 0.4;
            let into_late = self.pre[(self.pre_pos + REV_PRE - late_d) % REV_PRE];
            self.pre_pos = (self.pre_pos + 1) % REV_PRE;
            let o: [f32; 4] = core::array::from_fn(|k| self.line[k][self.pos[k]]);
            // (a Hadamard mix, orthonormal; then the damping and the decay)
            let hm = [
                (o[0] + o[1] + o[2] + o[3]) * 0.5,
                (o[0] - o[1] + o[2] - o[3]) * 0.5,
                (o[0] + o[1] - o[2] - o[3]) * 0.5,
                (o[0] - o[1] - o[2] + o[3]) * 0.5,
            ];
            for k in 0..4 {
                let v = diff * hm[k] + (1.0 - diff) * o[k];
                self.lp[k] = v * (1.0 - damp) + self.lp[k] * damp;
                self.line[k][self.pos[k]] = into_late * 0.5 + self.lp[k] * g[k];
                self.pos[k] = (self.pos[k] + 1) % self.len[k];
            }
            for (c, out) in output.iter_mut().enumerate() {
                let Some(out) = out.as_deref_mut() else { continue };
                let in_s = input.get(c).copied().flatten().map_or(0.0, |s| s[i]);
                let sign = if c & 1 == 1 { -1.0 } else { 1.0 };
                let l = sign * o[c % 4] + o[(c + 1) % 4] * 0.5;
                out[i] = p.dry * in_s + room * (refl * er * sign + late * l * 0.7);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_low_pass_keeps_the_lows_and_cuts_the_highs() {
        let f = Biquad::lowpass(500.0, 48_000.0);
        // (DC through a low pass: its gain is 1 once it settles)
        let mut dc = vec![1.0f32; 4800];
        let mut z = [0.0; 2];
        f.run(&mut dc, &mut z);
        assert!((dc[4799] - 1.0).abs() < 1e-3, "{}", dc[4799]);
        // (the Nyquist frequency: +1, -1, ... nearly gone)
        let mut hi: Vec<f32> = (0..4800).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let mut z = [0.0; 2];
        f.run(&mut hi, &mut z);
        assert!(hi[4000..].iter().all(|s| s.abs() < 1e-3));
    }

    #[test]
    fn a_state_gone_wrong_is_cleared_and_its_block_silenced() {
        let f = Biquad::lowpass(1000.0, 48_000.0);
        let mut s = [f32::NAN, 1.0, 1.0];
        let mut z = [0.0; 2];
        f.run(&mut s, &mut z);
        assert_eq!(s, [0.0; 3]);
        assert_eq!(z, [0.0; 2]);
    }

    fn room(decay_s: f64) -> ReverbParams {
        ReverbParams {
            refl: -1000.0,
            hf_ratio: 0.83,
            diffusion: 100.0,
            density: 100.0,
            hf_ref: 5000.0,
            decay_ns: (decay_s * 1e9) as i64,
            refl_delay_ns: 10_000_000,
            late_delay_ns: 20_000_000,
            ..ReverbParams::default()
        }
    }

    #[test]
    fn an_impulse_rings_after_its_delay_then_dies_away() {
        let mut r = Reverb::new(room(0.5));
        let n = 48_000;
        let mut input = vec![0f32; n];
        input[0] = 1.0;
        let (mut l, mut rr) = (vec![0f32; n], vec![0f32; n]);
        r.process(&[Some(&input), Some(&input)], &mut [Some(&mut l), Some(&mut rr)], n);
        // (nothing before the reflections' delay, 10 ms, and their first tap)
        assert!(l[..480].iter().all(|s| *s == 0.0));
        let early: f32 = l[480..9600].iter().map(|s| s.abs()).sum();
        let late: f32 = l[38_400..].iter().map(|s| s.abs()).sum();
        assert!(early > 0.0, "it rings");
        assert!(late < early * 0.01, "it dies away: {late} after {early}");
        assert!(l.iter().zip(&rr).any(|(a, b)| a != b), "the sides differ");
    }

    #[test]
    fn a_nan_in_does_not_stay_in_its_lines() {
        let mut r = Reverb::new(room(1.0));
        let input = [f32::NAN; 64];
        let mut out = [0f32; 64];
        r.process(&[Some(&input)], &mut [Some(&mut out)], 64);
        let zero = [0f32; 64];
        r.process(&[Some(&zero)], &mut [Some(&mut out)], 64);
        assert!(out.iter().all(|s| s.is_finite()));
    }
}
