// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps readsb's sample-count clock on the wall clock. readsb timestamps
//! every buffer from the number of samples it has read, so the stream we
//! write must stay in step with real time: when the dongle crystal drifts the
//! error grows, and once it exceeds the slip limit we insert or drop whole
//! padding buffers.

#[derive(Debug, Clone)]
pub struct ClockSlave {
    /// Samples per second.
    rate: f64,
    /// Correction threshold, seconds.
    slip_s: f64,
    /// Monotonic time of sample 0, `None` until reset.
    t0: Option<f64>,
    written: u64,
    correcting: bool,
    slips: u64,
}

/// What to do with the next buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CsAction {
    /// Padding samples to emit before this buffer.
    pub pad_before: usize,
    /// Drop this buffer.
    pub skip: bool,
}

impl ClockSlave {
    pub fn new(rate: f64, slip_s: f64) -> ClockSlave {
        ClockSlave {
            rate,
            slip_s,
            t0: None,
            written: 0,
            correcting: false,
            slips: 0,
        }
    }

    /// Restarts the count: sample 0 corresponds to time `t0`.
    pub fn reset(&mut self, t0: f64) {
        self.t0 = Some(t0);
        self.written = 0;
        self.correcting = false;
    }

    /// Seconds the written stream is ahead (+) or behind (-) of real time.
    pub fn error(&self, now: f64) -> f64 {
        match self.t0 {
            None => 0.0,
            Some(t0) => self.written as f64 / self.rate - (now - t0),
        }
    }

    /// Number of slips detected so far.
    pub fn slips(&self) -> u64 {
        self.slips
    }

    /// Decides what to do with the next buffer of `n` samples ending at time
    /// `now`. `may_adjust`: the buffer is padding, or hopping is disabled, so
    /// dropping it or inserting padding before it is acceptable.
    pub fn step(&mut self, now: f64, n: usize, may_adjust: bool) -> CsAction {
        let mut a = CsAction::default();
        let t0 = match self.t0 {
            Some(t0) => t0,
            None => {
                let t0 = now - n as f64 / self.rate;
                self.reset(t0);
                t0
            }
        };
        // Compare at the end of this buffer: written + n samples by time now.
        let err = (self.written as f64 + n as f64) / self.rate - (now - t0);
        let one_buf = n as f64 / self.rate;
        if !self.correcting && err.abs() > self.slip_s {
            self.correcting = true;
            self.slips += 1;
        }
        if !self.correcting || !may_adjust {
            return a;
        }
        if err < 0.0 {
            a.pad_before = (-err * self.rate).round() as usize;
            self.correcting = false;
        } else if err > one_buf {
            a.skip = true;
            self.correcting = err - one_buf > one_buf;
        } else {
            self.correcting = false;
        }
        a
    }

    /// Accounts for samples actually delivered (call after a successful
    /// write).
    pub fn commit(&mut self, n: usize) {
        self.written += n as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 2_400_000.0;
    const BUF: usize = 16384;

    /// Simulates `hours` of buffers whose real duration is
    /// BUF/(RATE*(1+ppm)); every `pad_every`-th buffer is padding.
    fn run(ppm: f64, hours: f64, pad_every: u64) -> (f64, u64) {
        let mut c = ClockSlave::new(RATE, 0.25);
        c.reset(0.0);
        let dt = BUF as f64 / (RATE * (1.0 + ppm * 1e-6));
        let n = (hours * 3600.0 / dt) as u64;
        let (mut now, mut max_err) = (0.0, 0.0f64);
        for i in 0..n {
            now += dt;
            let a = c.step(now, BUF, i % pad_every == 0);
            c.commit(a.pad_before);
            if !a.skip {
                c.commit(BUF);
            }
            max_err = max_err.max(c.error(now).abs());
        }
        (max_err, c.slips())
    }

    #[test]
    fn drift_plus_80ppm() {
        // Fast crystal: more samples than real time; padding buffers drop.
        let (e, s) = run(80.0, 24.0, 50);
        assert!(e < 0.26, "max err {e}");
        assert!((24..=30).contains(&s), "slips {s}"); // 6.9 s / 0.25 s
    }

    #[test]
    fn drift_minus_80ppm() {
        let (e, s) = run(-80.0, 24.0, 50);
        assert!(e < 0.26, "max err {e}");
        assert!((24..=30).contains(&s), "slips {s}");
    }

    #[test]
    fn no_drift_no_slip() {
        let (e, s) = run(0.0, 2.0, 50);
        assert_eq!(s, 0);
        assert!(e < 0.01);
    }

    #[test]
    fn late_start_pads_once() {
        let mut c = ClockSlave::new(RATE, 0.25);
        c.reset(0.0);
        // readsb started 1 s before the first buffer arrives.
        let a = c.step(1.0 + BUF as f64 / RATE, BUF, true);
        assert!((a.pad_before as f64 - RATE).abs() <= 2.0);
        assert!(!a.skip);
        assert_eq!(c.slips(), 1);
    }

    #[test]
    fn waits_for_adjustable_buffer() {
        let mut c = ClockSlave::new(RATE, 0.25);
        assert_eq!(c.error(5.0), 0.0);
        // Unset t0: first step initialises it.
        let a = c.step(10.0, BUF, false);
        assert_eq!(a, CsAction::default());
        c.commit(BUF);
        // Jump 0.5 s: behind, but data buffers must not be touched.
        let a = c.step(10.5 + BUF as f64 / RATE, BUF, false);
        assert_eq!(a, CsAction::default());
        c.commit(BUF);
        let a = c.step(10.5 + 2.0 * BUF as f64 / RATE, BUF, true);
        assert!((a.pad_before as f64 - 0.5 * RATE).abs() <= 2.0);
        assert_eq!(c.slips(), 1);
    }
}
