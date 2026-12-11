// SPDX-License-Identifier: GPL-3.0-or-later
//! Scheduler: global mode (search, locked, verify, backoff, fixed), the union
//! of the devices' windows under the duty cap, and the band the radio should
//! be on at any time. Pure: no I/O, time passed in.

use crate::band::Band;
use crate::config::{Config, LearnerCfg, RunMode};
use crate::defaults::{
    MAX_TRACK, MERGE_GAP_EXTRA_S, T_SWITCH_S, VERIFY_AFTER_LOCK_S, VERIFY_DWELL_PERIODS,
    WINDOW_CLOSE_EXTRA_S,
};
use crate::learner::{Tracker, TrkParams, TrkState};

/// Longest time before `want` must be asked again.
const REEVALUATE_S: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedMode {
    /// Parked on 433 until every required device locks.
    Search,
    /// Hop around predicted windows.
    Locked,
    /// Parked on 433 to check the lattice.
    Verify,
    /// Search gave up for a while: 1090 only.
    Backoff,
    /// Override adsb_only.
    Fixed1090,
    /// Override rtl433_only.
    Fixed433,
}

impl SchedMode {
    pub fn name(self) -> &'static str {
        match self {
            SchedMode::Search => "search",
            SchedMode::Locked => "locked",
            SchedMode::Verify => "verify",
            SchedMode::Backoff => "backoff",
            SchedMode::Fixed1090 => "adsb_only",
            SchedMode::Fixed433 => "rtl433_only",
        }
    }

    fn is_fixed(self) -> bool {
        matches!(self, SchedMode::Fixed1090 | SchedMode::Fixed433)
    }
}

/// One tracked device.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub trk: Tracker,
    pub tp: TrkParams,
    pub required: bool,
    pub last_lock_seen: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sched {
    pub dev: Vec<Device>,
    pub lc: LearnerCfg,
    pub t_switch: f64,
    pub override_mode: RunMode,
    pub mode: SchedMode,
    pub search_since: f64,
    pub backoff_until: f64,
    pub verify_until: f64,
    pub next_verify: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandWant {
    pub band: Band,
    /// Re-evaluate no later than this.
    pub until: f64,
}

impl Sched {
    pub fn new(c: &Config, now: f64) -> Sched {
        let dev = c
            .track
            .iter()
            .take(MAX_TRACK)
            .map(|t| Device {
                trk: Tracker::new(),
                tp: TrkParams::new(&c.learner, c.learner.latency_ms, t.burst_ms),
                required: t.required,
                last_lock_seen: f64::NEG_INFINITY,
            })
            .collect();
        Sched {
            dev,
            lc: c.learner.clone(),
            t_switch: T_SWITCH_S,
            override_mode: c.mode,
            mode: SchedMode::Search,
            search_since: now,
            backoff_until: 0.0,
            verify_until: 0.0,
            next_verify: f64::INFINITY,
        }
        .tick(now)
    }

    pub fn set_override(self, m: RunMode, now: f64) -> Sched {
        let leave_fixed = m == RunMode::Auto && self.mode.is_fixed();
        Sched {
            override_mode: m,
            mode: if leave_fixed {
                SchedMode::Search
            } else {
                self.mode
            },
            search_since: if leave_fixed { now } else { self.search_since },
            ..self
        }
        .tick(now)
    }

    pub fn set_t_switch(self, t_switch: f64) -> Sched {
        Sched { t_switch, ..self }
    }

    /// A decode of device `dev` at time `z`; unknown devices are ignored.
    pub fn on_event(self, dev: usize, z: f64) -> Sched {
        if dev >= self.dev.len() {
            return self;
        }
        let verifying = matches!(self.mode, SchedMode::Verify | SchedMode::Fixed433);
        let mut s = self;
        let d = &mut s.dev[dev];
        d.trk = d.trk.on_event(&d.tp, z, verifying);
        s.tick(z)
    }

    fn tracking(&self) -> impl Iterator<Item = &Device> {
        self.dev.iter().filter(|d| d.trk.is_tracking())
    }

    fn required_unlocked(&self) -> bool {
        self.dev.iter().any(|d| d.required && !d.trk.is_tracking())
    }

    fn max_period(&self) -> f64 {
        self.tracking().map(|d| d.trk.period).fold(0.0, f64::max)
    }

    /// Schedule a verification VERIFY_AFTER_LOCK_S after every new lock.
    fn note_new_locks(self) -> Sched {
        let mut next_verify = self.next_verify;
        let dev = self
            .dev
            .into_iter()
            .map(|d| {
                if d.trk.st == TrkState::Locked && d.trk.locked_at > d.last_lock_seen {
                    next_verify = next_verify.min(d.trk.locked_at + VERIFY_AFTER_LOCK_S);
                    Device {
                        last_lock_seen: d.trk.locked_at,
                        ..d
                    }
                } else {
                    d
                }
            })
            .collect();
        Sched {
            dev,
            next_verify,
            ..self
        }
    }

    fn searching(self, now: f64) -> Sched {
        Sched {
            mode: SchedMode::Search,
            search_since: now,
            ..self
        }
    }

    fn tick_search(self, now: f64) -> Sched {
        if self.mode == SchedMode::Backoff && now < self.backoff_until {
            return self;
        }
        let s = if self.mode == SchedMode::Search {
            self
        } else {
            self.searching(now)
        };
        if now - s.search_since >= s.lc.search_max_s {
            let backoff_until = now + s.lc.search_retry_s;
            return Sched {
                mode: SchedMode::Backoff,
                backoff_until,
                ..s
            };
        }
        s
    }

    fn tick_auto(self, now: f64) -> Sched {
        let s = if self.mode.is_fixed() {
            self.searching(now)
        } else {
            self
        };
        if s.required_unlocked() {
            return s.tick_search(now);
        }
        if s.mode == SchedMode::Verify && now < s.verify_until {
            return s;
        }
        let pmax = s.max_period();
        if s.lc.verify_every_s > 0.0 && now >= s.next_verify && pmax > 0.0 {
            let verify_until = now + VERIFY_DWELL_PERIODS * pmax;
            let next_verify = now + s.lc.verify_every_s;
            return Sched {
                mode: SchedMode::Verify,
                verify_until,
                next_verify,
                ..s
            };
        }
        Sched {
            mode: SchedMode::Locked,
            ..s
        }
    }

    pub fn tick(self, now: f64) -> Sched {
        let dev = self
            .dev
            .into_iter()
            .map(|d| Device {
                trk: d.trk.on_tick(&d.tp, now),
                ..d
            })
            .collect();
        let s = Sched { dev, ..self }.note_new_locks();
        match s.override_mode {
            RunMode::AdsbOnly => Sched {
                mode: SchedMode::Fixed1090,
                ..s
            },
            RunMode::Rtl433Only => Sched {
                mode: SchedMode::Fixed433,
                ..s
            },
            RunMode::Auto => s.tick_auto(now),
        }
    }

    fn duty_cap(&self) -> f64 {
        self.lc.max_433_duty.min(1.0 - self.lc.min_1090_duty)
    }

    /// Fraction of time on 433 for device `d` with margin `m`.
    fn device_duty(&self, d: &Device, m: f64) -> f64 {
        let w = d.tp.burst_s + 2.0 * m + WINDOW_CLOSE_EXTRA_S + 2.0 * self.t_switch;
        w / d.trk.period
    }

    /// Margin cap per device so that the union respects the duty limits
    /// (infinite when not tracking or when there is no need to cap).
    pub fn margin_caps(&self) -> Vec<f64> {
        let nat: Vec<f64> = self
            .dev
            .iter()
            .map(|d| {
                if d.trk.is_tracking() {
                    self.device_duty(d, d.trk.margin(&d.tp))
                } else {
                    0.0
                }
            })
            .collect();
        let total: f64 = nat.iter().sum();
        let cap = self.duty_cap();
        self.dev
            .iter()
            .zip(&nat)
            .map(|(d, &n)| {
                if total <= cap || !d.trk.is_tracking() {
                    return f64::INFINITY;
                }
                let allowed = n * cap / total * d.trk.period;
                let fixed = d.tp.burst_s + WINDOW_CLOSE_EXTRA_S + 2.0 * self.t_switch;
                ((allowed - fixed) / 2.0).max(0.0)
            })
            .collect()
    }

    /// Expected 433 duty of the current windows (0 when not hopping).
    pub fn planned_duty(&self) -> f64 {
        match self.mode {
            SchedMode::Locked => {}
            SchedMode::Search | SchedMode::Verify | SchedMode::Fixed433 => return 1.0,
            SchedMode::Backoff | SchedMode::Fixed1090 => return 0.0,
        }
        let caps = self.margin_caps();
        self.dev
            .iter()
            .zip(caps)
            .filter(|(d, _)| d.trk.is_tracking())
            .map(|(d, cap)| self.device_duty(d, d.trk.margin(&d.tp).min(cap)))
            .sum()
    }

    /// Radio-on intervals `(start, end)` (start includes t_switch) of the
    /// current and the next slot of every tracking device.
    fn intervals(&self) -> Vec<(f64, f64)> {
        let caps = self.margin_caps();
        self.dev
            .iter()
            .zip(caps)
            .filter(|(d, _)| d.trk.is_tracking())
            .flat_map(|(d, cap)| {
                (0..2).map(move |k| {
                    let w = d.trk.window(&d.tp, k, cap);
                    (w.open - self.t_switch, w.close)
                })
            })
            .collect()
    }

    /// Earliest radio-on interval that ends after `now`, merging intervals
    /// closer than 2 * t_switch + MERGE_GAP_EXTRA_S.
    fn next_interval(&self, now: f64) -> (f64, f64) {
        let iv = self.intervals();
        let first = iv.iter().filter(|(_, en)| *en > now).fold(
            (f64::INFINITY, f64::INFINITY),
            |best, &(st, en)| {
                if st < best.0 {
                    (st, en)
                } else {
                    best
                }
            },
        );
        if !first.0.is_finite() {
            return first;
        }
        let gap = 2.0 * self.t_switch + MERGE_GAP_EXTRA_S;
        let grow = |end: f64| {
            iv.iter().fold(
                end,
                |e, &(st, en)| if en > e && st <= e + gap { en } else { e },
            )
        };
        let end = std::iter::successors(Some(first.1), |&e| Some(grow(e)).filter(|&g| g > e))
            .last()
            .unwrap_or(first.1);
        (first.0, end)
    }

    /// The band the radio should be on at `now`, and until when.
    pub fn want(&self, now: f64) -> BandWant {
        let soon = now + REEVALUATE_S;
        let (band, until) = match self.mode {
            SchedMode::Fixed1090 => (Band::B1090, soon),
            SchedMode::Fixed433 | SchedMode::Search => (Band::B433, soon),
            SchedMode::Verify => (Band::B433, self.verify_until.min(soon)),
            SchedMode::Backoff => (Band::B1090, self.backoff_until.min(soon)),
            SchedMode::Locked => {
                let (a, b) = self.next_interval(now);
                if now >= a && now < b {
                    (Band::B433, b.min(soon))
                } else {
                    (Band::B1090, a.min(soon))
                }
            }
        };
        BandWant { band, until }
    }
}

#[cfg(test)]
#[path = "scheduler_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sched_scenarios.rs"]
mod scenarios;
