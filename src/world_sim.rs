// SPDX-License-Identifier: GPL-3.0-or-later
//! Event-driven simulation of the radio, the sensors and rtl_433 around the
//! scheduler (port of tests/world.h), used by the scenario tests.

use crate::band::Band;
use crate::config::{Config, LearnerCfg, RunMode, TrackCfg};
use crate::scheduler::{Sched, SchedMode};

/// Most decodes in flight between the radio and the scheduler.
const MAX_IN_FLIGHT: usize = 64;
/// Spread of the decode latency around its nominal value.
const LATENCY_JITTER_S: f64 = 0.01;

/// The C test defaults: one required Emax-W6 sensor, id 1428.
pub(crate) fn base_cfg() -> Config {
    let mut c = Config::default();
    c.track.push(TrackCfg {
        model: "Emax-W6".into(),
        id: Some(1428),
        channel: None,
        burst_ms: 150,
        required: true,
    });
    c
}

/// Prints a figure of a scenario test, uncaptured, so a test run shows it
/// next to the C test output it is compared with.
pub(crate) fn report(line: &str) {
    use std::io::Write;
    // A failed write to stderr only loses the figure; the asserts decide.
    let _ = writeln!(std::io::stderr(), "    {line}");
}

/// One simulated sensor.
#[derive(Debug, Clone, Default)]
pub(crate) struct Stream {
    pub p: f64,
    pub phase: f64,
    pub jitter: f64,
    pub miss: f64,
    pub d_true: f64,
    pub drift_ppm: f64,
    pub wander_ppm_h: f64,
    pub jump_at: f64,
    pub jump_s: f64,
    pub change_at: f64,
    pub p2: f64,
    /// Only even slots decode before this time.
    pub even_only_until: f64,
    /// Forced misses for slots in [miss_from, miss_to).
    pub miss_from: i64,
    pub miss_to: i64,
    pub dead: bool,
    pub lattice: f64,
    pub slot: i64,
    pub tx_start: f64,
    pub tx_end: f64,
    pub jumped: bool,
}

/// A sensor with the usual phase and on-air time of the C scenarios.
pub(crate) fn stream(p: f64, jitter: f64, miss: f64) -> Stream {
    Stream {
        p,
        phase: 3.0,
        jitter,
        miss,
        d_true: 0.12,
        ..Stream::default()
    }
}

impl Stream {
    fn period_at(&self, t: f64) -> f64 {
        let p = if self.change_at > 0.0 && t >= self.change_at {
            self.p2
        } else {
            self.p
        };
        let ppm = self.drift_ppm + self.wander_ppm_h * t / 3600.0;
        p * (1.0 + ppm * 1e-6)
    }
}

pub(crate) struct World {
    pub st: Vec<Stream>,
    pub s: Sched,
    pub now: f64,
    t_switch_true: f64,
    latency: f64,
    /// Band the radio is switching to or on.
    target: Band,
    /// `None` while switching.
    settled: Option<Band>,
    settled_since: f64,
    switch_done: f64,
    arr: Vec<(f64, usize)>,
    rng: u64,
    pub t_1090: f64,
    pub t_433: f64,
    pub t_switching: f64,
    pub acct_from: f64,
    pub decoded: Vec<i64>,
    pub sent: Vec<i64>,
    pub margin_from: f64,
    pub max_margin: f64,
}

impl World {
    pub fn new(c: &Config, seed: u64) -> World {
        let n = c.track.len();
        World {
            st: vec![Stream::default(); n],
            s: Sched::new(c, 0.0).set_t_switch(0.1),
            now: 0.0,
            t_switch_true: 0.1,
            latency: f64::from(c.learner.latency_ms) / 1000.0,
            target: Band::B433,
            settled: Some(Band::B433),
            settled_since: 0.0,
            switch_done: 0.0,
            arr: Vec::with_capacity(MAX_IN_FLIGHT),
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1),
            t_1090: 0.0,
            t_433: 0.0,
            t_switching: 0.0,
            acct_from: 0.0,
            decoded: vec![0; n],
            sent: vec![0; n],
            margin_from: f64::INFINITY,
            max_margin: 0.0,
        }
    }

    fn unif(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / 9_007_199_254_740_992.0
    }

    fn gauss(&mut self) -> f64 {
        let u = self.unif() + 1e-12;
        let v = self.unif();
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }

    fn next_tx(&mut self, i: usize) {
        let g = self.gauss();
        let x = &mut self.st[i];
        x.slot += 1;
        x.lattice += x.period_at(x.lattice);
        if x.jump_at > 0.0 && !x.jumped && x.lattice >= x.jump_at {
            x.lattice += x.jump_s;
            x.jumped = true;
        }
        x.tx_start = x.lattice + x.jitter * g;
        x.tx_end = x.tx_start + x.d_true;
    }

    pub fn start_streams(&mut self) {
        for i in 0..self.st.len() {
            let x = &mut self.st[i];
            x.lattice = x.phase - x.p;
            x.slot = -1;
            self.next_tx(i);
        }
    }

    fn decodes(&mut self, i: usize) -> bool {
        let x = &self.st[i];
        if x.dead || self.settled != Some(Band::B433) || self.settled_since > x.tx_start {
            return false;
        }
        if x.tx_start < x.even_only_until && x.slot.rem_euclid(2) != 0 {
            return false;
        }
        if x.slot >= x.miss_from && x.slot < x.miss_to {
            return false;
        }
        let miss = x.miss;
        self.unif() >= miss
    }

    fn next_time(&self, until: f64) -> f64 {
        let t = until.min(self.now + 1.0);
        let t = if self.settled.is_none() {
            t.min(self.switch_done)
        } else {
            t
        };
        let t = self.st.iter().map(|x| x.tx_end).fold(t, f64::min);
        let t = self.arr.iter().map(|a| a.0).fold(t, f64::min);
        if t > self.now {
            t
        } else {
            self.now + 1e-6
        }
    }

    fn account(&mut self, dt: f64) {
        if self.now < self.acct_from {
            return;
        }
        match self.settled {
            Some(Band::B1090) => self.t_1090 += dt,
            Some(Band::B433) => self.t_433 += dt,
            None => self.t_switching += dt,
        }
    }

    fn deliver(&mut self) {
        let mut k = 0;
        while k < self.arr.len() {
            let (z, dev) = self.arr[k];
            if z > self.now {
                k += 1;
                continue;
            }
            self.s = self.take_sched().on_event(dev, z);
            self.arr.swap_remove(k);
        }
    }

    fn transmissions(&mut self) {
        for i in 0..self.st.len() {
            if self.st[i].tx_end > self.now {
                continue;
            }
            self.sent[i] += 1;
            if self.decodes(i) && self.arr.len() < MAX_IN_FLIGHT {
                self.decoded[i] += 1;
                let z = self.st[i].tx_end + self.latency + LATENCY_JITTER_S * self.gauss();
                self.arr.push((z, i));
            }
            self.next_tx(i);
        }
    }

    fn track_margin(&mut self) {
        if self.now < self.margin_from || self.s.mode != SchedMode::Locked {
            return;
        }
        self.max_margin = self
            .s
            .dev
            .iter()
            .filter(|d| d.trk.is_tracking())
            .map(|d| d.trk.margin(&d.tp))
            .fold(self.max_margin, f64::max);
    }

    /// Moves the scheduler out (value semantics) leaving a cheap placeholder.
    fn take_sched(&mut self) -> Sched {
        let empty = Sched {
            dev: Vec::new(),
            lc: LearnerCfg::default(),
            t_switch: 0.0,
            override_mode: RunMode::Auto,
            mode: SchedMode::Search,
            search_since: 0.0,
            backoff_until: 0.0,
            verify_until: 0.0,
            next_verify: 0.0,
        };
        std::mem::replace(&mut self.s, empty)
    }

    /// Runs until time `end`.
    pub fn run(&mut self, end: f64) {
        while self.now < end {
            let bw = self.s.want(self.now);
            if bw.band != self.target {
                self.target = bw.band;
                self.settled = None;
                self.switch_done = self.now + self.t_switch_true;
            }
            let next = self.next_time(bw.until).min(end);
            self.account(next - self.now);
            self.now = next;
            if self.settled.is_none() && self.now >= self.switch_done {
                self.settled = Some(self.target);
                self.settled_since = self.now;
            }
            self.transmissions();
            self.deliver();
            let now = self.now;
            self.s = self.take_sched().tick(now);
            self.track_margin();
        }
    }

    pub fn duty_1090(&self) -> f64 {
        let tot = self.t_1090 + self.t_433 + self.t_switching;
        if tot > 0.0 {
            self.t_1090 / tot
        } else {
            0.0
        }
    }

    /// Runs one second at a time until device `dev` is locked; the lock
    /// time, or `None` at `limit`.
    pub fn run_until_lock(&mut self, dev: usize, limit: f64) -> Option<f64> {
        while self.now < limit {
            self.run(self.now + 1.0);
            if self.s.dev[dev].trk.st == crate::learner::TrkState::Locked {
                return Some(self.now);
            }
        }
        None
    }
}
