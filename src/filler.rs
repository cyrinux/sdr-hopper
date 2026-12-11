// SPDX-License-Identifier: GPL-3.0-or-later
//! Filler samples for rtl_433 while the radio is on 1090: noise whose RMS
//! follows the quietest block seen in the last few 433 windows, or
//! near-silence.

use crate::config::FillerKind;
use crate::defaults::{FILLER_INITIAL_RMS, FILLER_MIN_RMS, FILLER_WINDOWS};

/// xorshift32 step (Marsaglia 13/17/5).
#[inline]
pub(crate) fn xorshift(s: &mut u32) -> u32 {
    let mut x = *s;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *s = x;
    x
}

/// Uniform in [-1, 1).
#[inline]
pub(crate) fn unit(s: &mut u32) -> f64 {
    f64::from(xorshift(s)) / 2_147_483_648.0 - 1.0
}

/// Rounds `127.5 + v` half away from zero and clamps to a CU8 byte.
#[inline]
pub(crate) fn quant(v: f64) -> u8 {
    (127.5 + v).round().clamp(0.0, 255.0) as u8
}

/// RMS per component of complex CU8 samples (`buf.len() / 2` of them)
/// around 127.5.
pub fn cu8_rms(buf: &[u8]) -> f64 {
    let n = buf.len() / 2;
    if n == 0 {
        return 0.0;
    }
    let acc: f64 = buf[..2 * n]
        .iter()
        .map(|&b| {
            let v = f64::from(b) - 127.5;
            v * v
        })
        .sum();
    (acc / (2 * n) as f64).sqrt()
}

#[derive(Debug, Clone)]
pub struct Filler {
    kind: FillerKind,
    rng: u32,
    /// Per-window minimum block RMS.
    hist: [f64; FILLER_WINDOWS],
    n_hist: usize,
    next: usize,
    /// Running minimum in the current window.
    window_min: Option<f64>,
    /// Current target RMS per component, in LSB.
    rms: f64,
}

impl Filler {
    /// `seed` 0 picks a fixed non-zero seed.
    pub fn new(kind: FillerKind, seed: u32) -> Filler {
        Filler {
            kind,
            rng: if seed != 0 { seed } else { 0x9e37_79b9 },
            hist: [0.0; FILLER_WINDOWS],
            n_hist: 0,
            next: 0,
            window_min: None,
            rms: FILLER_INITIAL_RMS,
        }
    }

    /// Current target RMS per component, in LSB.
    pub fn rms(&self) -> f64 {
        self.rms
    }

    /// Fills `out` with complex CU8 samples (`out.len()` bytes).
    pub fn generate(&mut self, out: &mut [u8]) {
        if self.kind == FillerKind::Silence {
            for b in out.iter_mut() {
                *b = 127 + (xorshift(&mut self.rng) >> 31) as u8;
            }
            return;
        }
        // Sum of two uniforms on [-a, a): variance 2a^2/3.
        let a = self.rms / (2.0f64 / 3.0).sqrt();
        for b in out.iter_mut() {
            let u = unit(&mut self.rng);
            *b = quant(a * (u + unit(&mut self.rng)));
        }
    }

    /// Feeds the RMS of one decimated block received on 433.
    pub fn observe(&mut self, rms: f64) {
        match self.window_min {
            Some(m) if rms >= m => {}
            _ => self.window_min = Some(rms),
        }
    }

    /// Closes the current 433 window: its minimum enters the history.
    pub fn window_end(&mut self) {
        let Some(wmin) = self.window_min.take() else {
            return;
        };
        self.hist[self.next] = wmin;
        self.next = (self.next + 1) % FILLER_WINDOWS;
        if self.n_hist < FILLER_WINDOWS {
            self.n_hist += 1;
        }
        let m = self.hist[1..self.n_hist]
            .iter()
            .fold(self.hist[0], |a, &b| a.min(b));
        self.rms = m.max(FILLER_MIN_RMS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_rms_matches_target() {
        let mut f = Filler::new(FillerKind::Noise, 1);
        let mut buf = vec![0u8; 2 * 100_000];
        f.generate(&mut buf);
        assert!((cu8_rms(&buf) - FILLER_INITIAL_RMS).abs() <= 0.15);
        f.rms = 10.0;
        f.generate(&mut buf);
        assert!((cu8_rms(&buf) - 10.0).abs() <= 0.2);
    }

    #[test]
    fn silence_is_near_midpoint() {
        let mut f = Filler::new(FillerKind::Silence, 0);
        let mut buf = [0u8; 2000];
        f.generate(&mut buf);
        assert!(buf.iter().all(|&b| b == 127 || b == 128));
        assert!((cu8_rms(&buf) - 0.5).abs() <= 0.01);
        assert_eq!(cu8_rms(&[]), 0.0);
        assert_eq!(cu8_rms(&[200]), 0.0);
    }

    #[test]
    fn rms_tracks_min_of_last_windows() {
        let mut f = Filler::new(FillerKind::Noise, 1);
        f.window_end(); // empty window: no change
        assert_eq!(f.rms(), FILLER_INITIAL_RMS);
        let mins = [6.0, 5.0, 9.0, 7.0, 8.0, 8.0, 8.0, 8.0, 8.0, 8.0];
        for (w, m) in mins.iter().enumerate() {
            f.observe(m + 3.0);
            f.observe(*m);
            f.observe(m + 1.0);
            f.window_end();
            if w == 1 {
                assert!((f.rms() - 5.0).abs() < 1e-12);
            }
        }
        // Windows 2..9 remain: minimum is 7.
        assert!((f.rms() - 7.0).abs() < 1e-12);
        f.observe(0.01);
        f.window_end();
        assert!((f.rms() - FILLER_MIN_RMS).abs() < 1e-12);
    }

    #[test]
    fn quant_clamps() {
        assert_eq!(quant(-1000.0), 0);
        assert_eq!(quant(1000.0), 255);
        assert_eq!(quant(0.0), 128);
    }
}
