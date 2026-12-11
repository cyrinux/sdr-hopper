// SPDX-License-Identifier: GPL-3.0-or-later
//! Kaiser-windowed low-pass design and a polyphase complex decimator for CU8.

use std::f64::consts::PI;

use crate::defaults::{DECIM_FACTOR, FIR_CUTOFF_HZ, FIR_KAISER_BETA, FIR_TAPS, SAMPLE_RATE};

/// History length: the last `FIR_TAPS - 1` complex inputs.
const HIST: usize = FIR_TAPS - 1;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    let mut k = 1;
    while k < 64 && term > 1e-12 * sum {
        term *= q / (f64::from(k) * f64::from(k));
        sum += term;
        k += 1;
    }
    sum
}

/// Designs `n` taps (odd) of a windowed-sinc low-pass. `cutoff` is relative to
/// the sample rate (0..0.5). Taps are normalised to unit DC gain.
pub fn fir_design(n: usize, cutoff: f64, beta: f64) -> Vec<f64> {
    let m = (n as f64 - 1.0) / 2.0;
    let i0b = bessel_i0(beta);
    let mut taps: Vec<f64> = (0..n)
        .map(|i| {
            let x = i as f64 - m;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            let r = if m > 0.0 { x / m } else { 0.0 };
            sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0b
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    taps
}

/// Quantises unit-gain taps to Q15. The rounding residue goes on the largest
/// tap so the DC gain is exactly 32768.
pub fn fir_quantize_q15(taps: &[f64]) -> Vec<i16> {
    let mut out: Vec<i16> = taps.iter().map(|t| (t * 32768.0).round() as i16).collect();
    let total: i64 = out.iter().map(|&q| i64::from(q)).sum();
    let mut peak = 0;
    for (i, &q) in out.iter().enumerate() {
        if q > out[peak] {
            peak = i;
        }
    }
    if let Some(p) = out.get_mut(peak) {
        *p = (i64::from(*p) + (32768 - total)) as i16;
    }
    out
}

/// Frequency response magnitude in dB of real taps at `f` (relative to rate).
pub fn fir_response_db(taps: &[f64], f: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &t) in taps.iter().enumerate() {
        re += t * (2.0 * PI * f * i as f64).cos();
        im -= t * (2.0 * PI * f * i as f64).sin();
    }
    20.0 * ((re * re + im * im).sqrt() + 1e-300).log10()
}

/// Decimate-by-`DECIM_FACTOR` complex CU8 filter. State carries over, so
/// splitting the input anywhere gives bit-identical output.
#[derive(Debug, Clone)]
pub struct Decimator {
    taps: [i16; FIR_TAPS],
    /// Last `FIR_TAPS - 1` complex inputs as `2*u8-255`, interleaved I/Q.
    hist: [i16; 2 * HIST],
    /// Input samples to skip before the next output (0..DECIM_FACTOR).
    phase: usize,
    /// Output gain, Q8.
    gain_q8: i64,
}

#[inline]
fn centred(b: u8) -> i64 {
    2 * i64::from(b) - 255
}

#[inline]
fn to_u8(acc: i64, gain_q8: i64) -> u8 {
    // `>>` on i64 is an arithmetic shift, i.e. floor division by 2^24.
    (128 + ((acc * gain_q8) >> 24)).clamp(0, 255) as u8
}

impl Decimator {
    /// The default design (`FIR_TAPS` taps, `FIR_CUTOFF_HZ`, Kaiser
    /// `FIR_KAISER_BETA`) with the given output gain.
    pub fn new(gain: f64) -> Decimator {
        let design = fir_design(
            FIR_TAPS,
            FIR_CUTOFF_HZ / f64::from(SAMPLE_RATE),
            FIR_KAISER_BETA,
        );
        let mut taps = [0i16; FIR_TAPS];
        taps.copy_from_slice(&fir_quantize_q15(&design));
        Decimator {
            taps,
            hist: [0; 2 * HIST],
            phase: 0,
            gain_q8: (gain * 256.0).round() as i64,
        }
    }

    /// Q15 taps in use.
    pub fn taps(&self) -> &[i16; FIR_TAPS] {
        &self.taps
    }

    /// Number of output samples that `n_in` input samples produce from the
    /// current phase (also what [`Decimator::skip`] advances by).
    pub fn out_count(&self, n_in: usize) -> usize {
        if n_in > self.phase {
            (n_in - self.phase - 1) / DECIM_FACTOR + 1
        } else {
            0
        }
    }

    /// Processes `input.len() / 2` complex CU8 samples and writes CU8 output.
    /// Returns the number of complex output samples written.
    ///
    /// # Panics
    /// If `out` is shorter than `2 * out_count(input.len() / 2)` bytes.
    pub fn process(&mut self, input: &[u8], out: &mut [u8]) -> usize {
        let n_in = input.len() / 2;
        let input = &input[..2 * n_in];
        let n_out = self.out_count(n_in);
        for (i, o) in out[..2 * n_out].chunks_exact_mut(2).enumerate() {
            let newest = HIST + self.phase + i * DECIM_FACTOR;
            let (ai, aq) = self.one_output(input, newest);
            o[0] = to_u8(ai, self.gain_q8);
            o[1] = to_u8(aq, self.gain_q8);
        }
        self.phase = self.phase + n_out * DECIM_FACTOR - n_in;
        self.keep_history(input);
        n_out
    }

    /// Advances the phase over `n_in` samples that are not processed, and
    /// clears the history. Returns `out_count(n_in)` evaluated before the call.
    pub fn skip(&mut self, n_in: usize) -> usize {
        let n_out = self.out_count(n_in);
        self.phase = self.phase + n_out * DECIM_FACTOR - n_in;
        self.hist = [0; 2 * HIST];
        n_out
    }

    /// Input sample `k` of the virtual stream `hist ++ input`, channel `c`.
    #[inline]
    fn sample_at(&self, input: &[u8], k: usize, c: usize) -> i64 {
        if k < HIST {
            i64::from(self.hist[2 * k + c])
        } else {
            centred(input[2 * (k - HIST) + c])
        }
    }

    /// Accumulators (I, Q) of the output whose newest input is `newest`.
    fn one_output(&self, input: &[u8], newest: usize) -> (i64, i64) {
        let first = newest - HIST;
        let (mut ai, mut aq) = (0i64, 0i64);
        let rev = self.taps.iter().rev().map(|&h| i64::from(h));
        if first >= HIST {
            let p = &input[2 * (first - HIST)..2 * (first - HIST + FIR_TAPS)];
            for (h, s) in rev.zip(p.chunks_exact(2)) {
                ai += h * centred(s[0]);
                aq += h * centred(s[1]);
            }
        } else {
            for (j, h) in rev.enumerate() {
                ai += h * self.sample_at(input, first + j, 0);
                aq += h * self.sample_at(input, first + j, 1);
            }
        }
        (ai, aq)
    }

    fn keep_history(&mut self, input: &[u8]) {
        let n_in = input.len() / 2;
        if n_in >= HIST {
            let p = &input[2 * (n_in - HIST)..];
            for (h, &b) in self.hist.iter_mut().zip(p) {
                *h = (2 * i16::from(b)) - 255;
            }
            return;
        }
        let keep = HIST - n_in;
        self.hist.copy_within(2 * n_in.., 0);
        for (h, &b) in self.hist[2 * keep..].iter_mut().zip(input) {
            *h = (2 * i16::from(b)) - 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filler::xorshift;

    const RATE: f64 = SAMPLE_RATE as f64;

    fn random_bytes(n: usize, seed: u32) -> Vec<u8> {
        let mut s = seed;
        (0..n).map(|_| (xorshift(&mut s) >> 24) as u8).collect()
    }

    fn tone(n: usize, f: f64, amp: f64) -> Vec<u8> {
        let mut v = Vec::with_capacity(2 * n);
        for i in 0..n {
            let ph = 2.0 * PI * f * i as f64 / RATE;
            v.push((127.5 + amp * ph.cos()).round() as u8);
            v.push((127.5 + amp * ph.sin()).round() as u8);
        }
        v
    }

    #[test]
    fn design_response() {
        let taps = fir_design(FIR_TAPS, FIR_CUTOFF_HZ / RATE, FIR_KAISER_BETA);
        assert!((taps.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        assert!((taps[3] - taps[FIR_TAPS - 4]).abs() < 1e-15);
        let ripple = (0..=90)
            .map(|k| fir_response_db(&taps, f64::from(k) * 1e3 / RATE).abs())
            .fold(0.0, f64::max);
        assert!(ripple < 0.5, "ripple {ripple}");
        let worst = (0..=525)
            .map(|k| fir_response_db(&taps, (150e3 + f64::from(k) * 2e3) / RATE))
            .fold(-1e9, f64::max);
        assert!(worst <= -55.0, "stopband {worst}");
    }

    #[test]
    fn q15_dc_gain_exact() {
        let taps = fir_design(FIR_TAPS, FIR_CUTOFF_HZ / RATE, FIR_KAISER_BETA);
        let q = fir_quantize_q15(&taps);
        assert_eq!(q.iter().map(|&x| i64::from(x)).sum::<i64>(), 32768);
        let d = Decimator::new(1.0);
        assert_eq!(&d.taps()[..], &q[..]);
    }

    #[test]
    fn split_is_bit_exact() {
        const N: usize = 50_000;
        let input = random_bytes(2 * N, 3);
        let (mut a, mut b) = (Decimator::new(3.0), Decimator::new(3.0));
        let mut one = vec![0u8; 2 * N];
        let mut parts = vec![0u8; 2 * N];
        let n1 = a.process(&input, &mut one);
        assert_eq!(n1, N / DECIM_FACTOR);
        let (mut pos, mut outn, mut s) = (0, 0, 11u32);
        while pos < N {
            let step = (1 + (xorshift(&mut s) % 3000) as usize).min(N - pos);
            outn += b.process(&input[2 * pos..2 * (pos + step)], &mut parts[2 * outn..]);
            pos += step;
        }
        assert_eq!(outn, n1);
        assert_eq!(one[..2 * n1], parts[..2 * n1]);
    }

    #[test]
    fn skip_keeps_phase() {
        let mut d = Decimator::new(1.0);
        let buf = vec![127u8; 2 * 4000];
        let mut out = vec![0u8; 2 * 500];
        let (mut total, mut in_total, mut s) = (0, 0, 5u32);
        for i in 0..1000 {
            let n = 1 + (xorshift(&mut s) % 4000) as usize;
            let expect = d.out_count(n);
            let got = if i % 2 == 1 {
                d.skip(n)
            } else {
                d.process(&buf[..2 * n], &mut out)
            };
            assert_eq!(got, expect);
            total += got;
            in_total += n;
        }
        // Outputs land on input indices 0, 10, 20, ... of the whole stream.
        assert_eq!(total, in_total.div_ceil(DECIM_FACTOR));
    }

    #[test]
    fn tone_scaling_and_clipping() {
        const N: usize = 24_000;
        let input = tone(N, 20e3, 10.0);
        let mut out = vec![0u8; 2 * N];
        let mut d = Decimator::new(3.0);
        let n = d.process(&input, &mut out);
        let acc: f64 = (100..n)
            .map(|i| {
                let (re, im) = (
                    f64::from(out[2 * i]) - 127.5,
                    f64::from(out[2 * i + 1]) - 127.5,
                );
                (re * re + im * im).sqrt()
            })
            .sum();
        assert!((acc / (n - 100) as f64 - 30.0).abs() <= 1.0);
        let mut d = Decimator::new(3.0);
        let n = d.process(&vec![255u8; 2 * N], &mut out);
        assert_eq!(out[2 * (n - 1)], 255);
        let n = d.process(&vec![0u8; 2 * N], &mut out);
        assert_eq!(out[2 * (n - 1)], 0);
    }

    #[test]
    fn out_of_band_rejected() {
        const N: usize = 48_000;
        let input = tone(N, 400e3, 100.0);
        let mut out = vec![0u8; 2 * N];
        let n = Decimator::new(1.0).process(&input, &mut out);
        let peak = (100..n)
            .map(|i| (f64::from(out[2 * i]) - 127.5).abs())
            .fold(0.0, f64::max);
        assert!(peak <= 1.5, "peak {peak}");
    }

    #[test]
    fn tiny_buffers_and_empty_input() {
        let input = random_bytes(2 * 1000, 7);
        let (mut a, mut b) = (Decimator::new(2.0), Decimator::new(2.0));
        let mut one = vec![0u8; 2000];
        let mut parts = vec![0u8; 2000];
        let n1 = a.process(&input, &mut one);
        let mut outn = b.process(&[], &mut parts);
        assert_eq!(outn, 0);
        for c in input.chunks(6) {
            outn += b.process(c, &mut parts[2 * outn..]);
        }
        assert_eq!(outn, n1);
        assert_eq!(one[..2 * n1], parts[..2 * n1]);
        assert_eq!(b.skip(0), 0);
    }
}
