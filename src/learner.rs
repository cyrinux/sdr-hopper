// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-device lattice tracker: acquisition (SEARCH), then a two-state Kalman
//! filter on (next arrival time, period). Pure: time and events are passed in,
//! every update returns a new value. Times are monotonic seconds.

use crate::acquire::{self, AcqResult};
use crate::config::LearnerCfg;
use crate::defaults::{
    ACQ_KEEP, BIG_RESID_RUN, DEADLINE_EXTRA_S, DUP_WINDOW_MAX_S, HIT_RATE_ALPHA, KF_MARGIN_SIGMAS,
    KF_Q_PERIOD_PPM, KF_Q_PHASE, KF_SM_INIT, KF_SM_MAX, KF_SM_MIN, KF_SR_MIN, LOST_PROB,
    N_LOST_MAX, N_LOST_MIN, STATE_DRIFT_PPM, TENTATIVE_MAX_MISSES, WINDOW_CLOSE_EXTRA_S,
};

/// Bounds of the hit-rate estimate.
const HIT_RATE_MIN: f64 = 0.05;
const HIT_RATE_MAX: f64 = 1.0;
/// Hit rate above which the lost threshold is the floor.
const HIT_RATE_SURE: f64 = 0.999;
/// Measurement-noise EMA: weight of the old value and gain on |y|.
const SM_KEEP: f64 = 0.9;
const SM_GAIN: f64 = 0.1 * 1.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrkState {
    Search,
    Tentative,
    Locked,
}

impl TrkState {
    pub fn name(self) -> &'static str {
        match self {
            TrkState::Search => "search",
            TrkState::Tentative => "tentative",
            TrkState::Locked => "locked",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrkParams {
    pub lc: LearnerCfg,
    /// L: burst end to JSON line.
    pub latency_s: f64,
    /// D: on-air length.
    pub burst_s: f64,
}

impl TrkParams {
    pub fn new(lc: &LearnerCfg, latency_ms: u32, burst_ms: u32) -> TrkParams {
        TrkParams {
            lc: lc.clone(),
            latency_s: f64::from(latency_ms) / 1000.0,
            burst_s: f64::from(burst_ms) / 1000.0,
        }
    }
}

/// Radio-on window of one slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// The radio must be on 433 and settled from here.
    pub open: f64,
    /// The radio may leave from here.
    pub close: f64,
    /// Last arrival time attributed to this slot.
    pub deadline: f64,
    pub margin: f64,
}

/// What [`Tracker::restore`] needs from a saved state, in the caller's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub period: f64,
    pub phi: f64,
    pub cov: [[f64; 2]; 2],
    pub sm: f64,
    pub hit_rate: f64,
    /// Seconds since the snapshot was taken.
    pub age: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tracker {
    pub st: TrkState,
    /// Recent arrivals while searching (first `n_arr` are valid).
    pub arr: [f64; ACQ_KEEP],
    pub n_arr: usize,
    /// Period kept for fast relock, 0 if none.
    pub p_old: f64,
    /// Predicted arrival time of the current slot.
    pub phi: f64,
    pub period: f64,
    pub cov: [[f64; 2]; 2],
    /// Measurement noise estimate.
    pub sm: f64,
    pub hit_rate: f64,
    pub hits: u64,
    pub misses: u64,
    pub consec_miss: u32,
    pub big_run: u32,
    pub tent_misses: u32,
    /// -inf when none.
    pub last_event: f64,
    /// Time of the last lock, -inf when none.
    pub locked_at: f64,
    pub last_y: f64,
    pub lost_count: u32,
    pub verify_fails: u32,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker {
            st: TrkState::Search,
            arr: [0.0; ACQ_KEEP],
            n_arr: 0,
            p_old: 0.0,
            phi: 0.0,
            period: 0.0,
            cov: [[0.0; 2]; 2],
            sm: KF_SM_INIT,
            hit_rate: 0.0,
            hits: 0,
            misses: 0,
            consec_miss: 0,
            big_run: 0,
            tent_misses: 0,
            last_event: f64::NEG_INFINITY,
            locked_at: f64::NEG_INFINITY,
            last_y: 0.0,
            lost_count: 0,
            verify_fails: 0,
        }
    }
}

/// Consecutive misses that declare the lattice lost at this hit rate.
pub fn n_lost(hit_rate: f64) -> u32 {
    if hit_rate <= 0.0 {
        return N_LOST_MAX;
    }
    if hit_rate >= HIT_RATE_SURE {
        return N_LOST_MIN;
    }
    let n = (LOST_PROB.ln() / (1.0 - hit_rate).ln()).ceil();
    // NaN saturates to 0 and is clamped to the floor.
    (n as u32).clamp(N_LOST_MIN, N_LOST_MAX)
}

impl Tracker {
    pub fn new() -> Tracker {
        Tracker::default()
    }

    pub fn is_tracking(&self) -> bool {
        self.st != TrkState::Search
    }

    /// Arrivals collected while searching.
    pub fn arrivals(&self) -> &[f64] {
        &self.arr[..self.n_arr]
    }

    fn to_search(self, p_old: f64) -> Tracker {
        Tracker {
            st: TrkState::Search,
            p_old,
            n_arr: 0,
            consec_miss: 0,
            big_run: 0,
            tent_misses: 0,
            ..self
        }
    }

    /// Lock from an acquisition result at time `now`. A result without a
    /// positive finite period or a finite phase leaves the tracker unchanged.
    pub fn lock(self, a: &AcqResult, now: f64) -> Tracker {
        if !(a.period > 0.0 && a.period.is_finite() && a.phi.is_finite() && now.is_finite()) {
            return self;
        }
        let sr = a.sigma.max(KF_SR_MIN);
        let span = if a.span > 0 { a.span } else { 1 } as f64;
        let c11 = 2.0 * sr / span;
        let locked = Tracker {
            st: TrkState::Locked,
            period: a.period,
            phi: a.phi,
            cov: [[sr * sr, 0.0], [0.0, c11 * c11]],
            sm: KF_SM_INIT,
            hit_rate: (a.n as f64 / (span + 1.0)).clamp(HIT_RATE_MIN, HIT_RATE_MAX),
            consec_miss: 0,
            big_run: 0,
            tent_misses: 0,
            n_arr: 0,
            locked_at: now,
            ..self
        };
        std::iter::successors(Some(locked), |t| Some(t.predict()))
            .find(|t| t.phi > now)
            .unwrap_or(locked)
    }

    /// Advance to the next slot: phi += P and C = F C F' + Q.
    fn predict(self) -> Tracker {
        let [[c00, c01], [_, c11]] = self.cov;
        let qp = KF_Q_PERIOD_PPM * self.period;
        let n01 = c01 + c11;
        Tracker {
            phi: self.phi + self.period,
            cov: [
                [c00 + 2.0 * c01 + c11 + KF_Q_PHASE * KF_Q_PHASE, n01],
                [n01, c11 + qp * qp],
            ],
            ..self
        }
    }

    fn kalman_hit(self, y: f64) -> Tracker {
        let [[c00, c01], [c10, c11]] = self.cov;
        let s = c00 + self.sm * self.sm;
        let (k0, k1) = (c00 / s, c10 / s);
        let n01 = (1.0 - k0) * c01;
        Tracker {
            phi: self.phi + k0 * y,
            period: self.period + k1 * y,
            cov: [[(1.0 - k0) * c00, n01], [n01, c11 - k1 * c01]],
            sm: (SM_KEEP * self.sm + SM_GAIN * y.abs()).clamp(KF_SM_MIN, KF_SM_MAX),
            hits: self.hits + 1,
            consec_miss: 0,
            hit_rate: (1.0 - HIT_RATE_ALPHA) * self.hit_rate + HIT_RATE_ALPHA,
            last_y: y,
            ..self
        }
        .predict()
    }

    /// Natural margin of the current slot (before any duty cap).
    pub fn margin(&self, p: &TrkParams) -> f64 {
        let m = KF_MARGIN_SIGMAS * (self.cov[0][0] + self.sm * self.sm).sqrt();
        m.clamp(p.lc.margin_min_s, p.lc.margin_max_s)
    }

    /// Window of the current slot (k = 0) or the one after (k = 1), with the
    /// margin limited to `m_cap`.
    pub fn window(&self, p: &TrkParams, k: u32, m_cap: f64) -> Window {
        let m = self.margin(p).min(m_cap);
        let phi = self.phi + f64::from(k) * self.period;
        let close = phi - p.latency_s + m + WINDOW_CLOSE_EXTRA_S;
        Window {
            margin: m,
            open: phi - p.latency_s - p.burst_s - m,
            close,
            deadline: close + p.latency_s + DEADLINE_EXTRA_S,
        }
    }

    fn on_miss(self) -> Tracker {
        Tracker {
            misses: self.misses + 1,
            consec_miss: self.consec_miss + 1,
            tent_misses: self.tent_misses + 1,
            hit_rate: self.hit_rate * (1.0 - HIT_RATE_ALPHA),
            ..self
        }
        .predict()
    }

    fn is_lost(&self) -> bool {
        if self.st == TrkState::Tentative {
            self.tent_misses >= TENTATIVE_MAX_MISSES
        } else {
            self.consec_miss >= n_lost(self.hit_rate)
        }
    }

    fn lose(self) -> Tracker {
        Tracker {
            lost_count: self.lost_count + 1,
            ..self
        }
        .to_search(self.period)
    }

    /// Close every slot whose deadline passed before `now` (misses).
    pub fn on_tick(self, p: &TrkParams, now: f64) -> Tracker {
        let mut t = self;
        while t.is_tracking() && now > t.window(p, 0, f64::INFINITY).deadline {
            t = t.on_miss();
            if t.is_lost() {
                t = t.lose();
            }
        }
        t
    }

    fn push_arrival(self, z: f64) -> Tracker {
        let mut arr = self.arr;
        let n = if self.n_arr == ACQ_KEEP {
            arr.copy_within(1.., 0);
            ACQ_KEEP - 1
        } else {
            self.n_arr
        };
        arr[n] = z;
        Tracker {
            arr,
            n_arr: n + 1,
            ..self
        }
    }

    fn search_event(self, p: &TrkParams, z: f64) -> Tracker {
        let t = self.push_arrival(z);
        let arr = t.arrivals();
        let enough = t.n_arr >= p.lc.acq_hits as usize;
        acquire::fast_relock(arr, t.p_old)
            .or_else(|| {
                if enough {
                    acquire::fit(arr, &p.lc)
                } else {
                    None
                }
            })
            .map_or(t, |a| t.lock(&a, z))
    }

    fn tracking_event(self, p: &TrkParams, z: f64, verifying: bool) -> Tracker {
        let m = self.margin(p);
        let y = z - self.phi;
        if y.abs() <= m + DEADLINE_EXTRA_S {
            let t = Tracker {
                big_run: if y.abs() > m { self.big_run + 1 } else { 0 },
                st: TrkState::Locked,
                ..self
            }
            .kalman_hit(y);
            return if t.big_run >= BIG_RESID_RUN {
                t.lose()
            } else {
                t
            };
        }
        let yk = y - self.period * (y / self.period).round();
        if verifying && yk.abs() > m {
            // Off-lattice decode while parked on 433: the lattice is wrong.
            return Tracker {
                verify_fails: self.verify_fails + 1,
                ..self
            }
            .to_search(0.0)
            .push_arrival(z);
        }
        self
    }

    /// A matching decode arrived at time `z`. `verifying`: the radio is
    /// parked on 433 for a lattice check, so an off-lattice event means the
    /// lattice is wrong. A non-finite `z` is ignored.
    pub fn on_event(self, p: &TrkParams, z: f64, verifying: bool) -> Tracker {
        let dup = DUP_WINDOW_MAX_S.min(p.lc.period_min_s / 2.0);
        if !z.is_finite() || z - self.last_event < dup {
            return self;
        }
        let t = Tracker {
            last_event: z,
            ..self
        }
        .on_tick(p, z);
        if t.is_tracking() {
            t.tracking_event(p, z, verifying)
        } else {
            t.search_event(p, z)
        }
    }

    /// Restore from a saved state (in the same clock as `now`). An invalid
    /// period, phase or age gives a fresh tracker; a too old or too uncertain
    /// one searches with the period kept for fast relock.
    pub fn restore(s: &Snapshot, p: &TrkParams, now: f64) -> Tracker {
        let fresh = Tracker::new();
        let period_ok = s.period >= p.lc.period_min_s && s.period <= p.lc.period_max_s;
        let finite = [s.phi, s.sm, s.hit_rate, now]
            .iter()
            .chain(s.cov.iter().flatten())
            .all(|v| v.is_finite());
        if !period_ok || s.age.is_nan() || s.age < 0.0 || !finite {
            return fresh;
        }
        if s.age > p.lc.state_max_age_s {
            return fresh.to_search(s.period);
        }
        let drift = STATE_DRIFT_PPM * s.age;
        let mut cov = s.cov;
        cov[0][0] += drift * drift;
        let phi = if now >= s.phi {
            s.phi + (((now - s.phi) / s.period).floor() + 1.0) * s.period
        } else {
            s.phi
        };
        let m0 = KF_MARGIN_SIGMAS * cov[0][0].sqrt();
        if m0.is_nan() || m0 > p.lc.margin_max_s {
            return fresh.to_search(s.period);
        }
        Tracker {
            st: TrkState::Tentative,
            period: s.period,
            phi,
            cov,
            sm: s.sm.clamp(KF_SM_MIN, KF_SM_MAX),
            hit_rate: s.hit_rate.clamp(HIT_RATE_MIN, HIT_RATE_MAX),
            locked_at: now,
            ..fresh
        }
    }
}

#[cfg(test)]
#[path = "learner_tests.rs"]
mod tests;
