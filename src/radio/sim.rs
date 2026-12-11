// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic radio: 2.4 Msps in real time. On 433, noise plus Emax-W6 bursts
//! on a wall-clock lattice (period, phase, jitter, miss probability); on 1090,
//! noise plus one DF17 frame every `modes_ms`. A retune blocks `call_ms` and
//! is followed by `garbage_ms` of strong noise. Options:
//! "period=8,jitter=0.02,miss=0.3,seed=1". With `log=<path>`, every scheduled
//! slot is appended as a JSON line `{"slot","t_wall","sent"}`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

use super::file::Worker;
use super::{BufferSink, Radio};
use crate::band::Band;
use crate::config::RadioCfg;
use crate::defaults::{SAMPLE_RATE, USB_BUF_BYTES};
use crate::filler::{quant, unit, xorshift};
use crate::simgen::{emax_samples, emax_waveform, modes_waveform, EMAX_DEV_HZ, MODES_TEST_FRAME};
use crate::time::{mono_now, sleep_s, wall_now};

const SIM_BUF_SAMPLES: usize = USB_BUF_BYTES / 2;
const RATE: f64 = SAMPLE_RATE as f64;

#[derive(Debug, Clone, PartialEq)]
pub struct SimOpts {
    pub period: f64,
    pub phase: f64,
    pub jitter: f64,
    pub miss: f64,
    pub amp: f64,
    pub noise: f64,
    pub call_ms: f64,
    pub garbage_ms: f64,
    pub modes_ms: f64,
    pub modes_amp: f64,
    pub seed: u32,
    /// Seconds stop() blocks first, like a wedged USB device (tests).
    pub stop_hang_s: f64,
    /// Slot log path; empty for none.
    pub log: String,
}

impl Default for SimOpts {
    fn default() -> Self {
        SimOpts {
            period: 30.0,
            phase: 0.0,
            jitter: 0.02,
            miss: 0.0,
            amp: 20.0,
            noise: 3.0,
            call_ms: 60.0,
            garbage_ms: 20.0,
            modes_ms: 50.0,
            modes_amp: 60.0,
            seed: 1,
            stop_hang_s: 0.0,
            log: String::new(),
        }
    }
}

impl SimOpts {
    /// Parses "k=v,k=v". Numbers follow C `atof` for garbage (0). Unknown
    /// keys and out-of-range values are errors; `burst_ms` is accepted and
    /// ignored.
    pub fn parse(s: &str) -> anyhow::Result<SimOpts> {
        let mut o = SimOpts::default();
        for t in s.split(',').filter(|t| !t.is_empty()) {
            let Some((k, val)) = t.split_once('=') else {
                anyhow::bail!("sim option '{t}' needs a value");
            };
            let v = val.trim().parse::<f64>().unwrap_or(0.0);
            match k {
                "log" => o.log = val.to_owned(),
                "period" if v >= 1.0 => o.period = v,
                "phase" => o.phase = v,
                "jitter" if v >= 0.0 => o.jitter = v,
                "miss" if (0.0..1.0).contains(&v) => o.miss = v,
                "amp" => o.amp = v,
                "noise" if v >= 0.0 => o.noise = v,
                "call_ms" if v >= 0.0 => o.call_ms = v,
                "garbage_ms" if v >= 0.0 => o.garbage_ms = v,
                "modes_ms" if v >= 1.0 => o.modes_ms = v,
                "seed" => o.seed = v as u32,
                "stop_hang_s" if v >= 0.0 => o.stop_hang_s = v,
                "burst_ms" => {}
                _ => anyhow::bail!("bad sim option '{k}'"),
            }
        }
        Ok(o)
    }
}

/// Approximately normal: sum of four uniforms, variance 4/3, scaled to ~1.
fn gauss(s: &mut u32) -> f64 {
    (unit(s) + unit(s) + unit(s) + unit(s)) * 0.866_025_4
}

/// State shared between the streaming thread and `tune`.
#[derive(Debug, Default)]
struct Shared {
    band: AtomicU8,
    /// Sample index before which the output is strong noise.
    garbage_until: AtomicU64,
    /// Samples produced.
    sample: AtomicU64,
}

/// Generator state, owned by the streaming thread while it runs.
struct Gen {
    o: SimOpts,
    shared: Arc<Shared>,
    emax: Vec<f32>,
    modes: Vec<f32>,
    rng: u32,
    /// Monotonic time of sample 0.
    t0: f64,
    /// Wall minus monotonic time.
    wall_off: f64,
    /// First lattice index.
    k0: f64,
    /// Sample index of the next scheduled burst start.
    next_tx: f64,
    slot: i64,
    log: Option<File>,
    modes_sent_1090: u64,
}

impl Gen {
    fn schedule_next(&mut self) {
        loop {
            self.slot += 1;
            let t_wall = (self.k0 + self.slot as f64) * self.o.period
                + self.o.phase
                + self.o.jitter * gauss(&mut self.rng);
            let sent = f64::from(xorshift(&mut self.rng) % 1_000_000) / 1e6 >= self.o.miss;
            if let Some(f) = self.log.as_mut() {
                let line = format!(
                    "{{\"slot\":{},\"t_wall\":{t_wall:.3},\"sent\":{sent}}}\n",
                    self.slot
                );
                if let Err(e) = f.write_all(line.as_bytes()).and_then(|()| f.flush()) {
                    tracing::warn!("sim: slot log write failed: {e}");
                }
            }
            if sent {
                self.next_tx = (t_wall - self.wall_off - self.t0) * RATE;
                return;
            }
        }
    }

    fn add_emax(&self, buf: &mut [u8], s0: u64) {
        let (start, n) = (self.next_tx, self.emax.len() / 2);
        let (b0, b1) = (s0 as f64, (s0 + SIM_BUF_SAMPLES as u64) as f64);
        if start + n as f64 <= b0 || start >= b1 {
            return;
        }
        for (j, s) in buf.chunks_exact_mut(2).enumerate() {
            let k = (s0 + j as u64) as f64 - start;
            if k < 0.0 || k >= n as f64 {
                continue;
            }
            let i = k as usize;
            for (b, &e) in s.iter_mut().zip(&self.emax[2 * i..2 * i + 2]) {
                *b = quant(f64::from(*b) - 127.5 + self.o.amp * f64::from(e));
            }
        }
    }

    fn add_modes(&mut self, buf: &mut [u8], s0: u64) {
        let every = (self.o.modes_ms * 1e-3 * RATE) as u64;
        let (n, end) = (self.modes.len() as u64, s0 + SIM_BUF_SAMPLES as u64);
        for s in s0..end {
            let k = s % every;
            if k == 0 && s + n <= end {
                self.modes_sent_1090 += 1;
            }
            if k < n && s - k >= s0 && s - k + n <= end {
                let j = 2 * (s - s0) as usize;
                let v = f64::from(buf[j]) - 127.5
                    + self.o.modes_amp * f64::from(self.modes[k as usize]);
                buf[j] = quant(v);
            }
        }
    }

    fn fill_buffer(&mut self, buf: &mut [u8], s0: u64) {
        let garbage = s0 < self.shared.garbage_until.load(Ordering::SeqCst);
        let sigma = if garbage { 40.0 } else { self.o.noise };
        for b in buf.iter_mut() {
            *b = quant(sigma * gauss(&mut self.rng));
        }
        if garbage {
            return;
        }
        if self.shared.band.load(Ordering::SeqCst) == Band::B433 as u8 {
            self.add_emax(buf, s0);
        } else {
            self.add_modes(buf, s0);
        }
        let burst_end = self.next_tx + (self.emax.len() / 2) as f64;
        if burst_end < (s0 + SIM_BUF_SAMPLES as u64) as f64 {
            self.schedule_next();
        }
    }

    /// Anchors the lattice on the clocks; the first burst is at least 1 s
    /// away.
    fn begin(&mut self) {
        self.t0 = mono_now();
        self.wall_off = wall_now() - self.t0;
        self.k0 = ((self.t0 + self.wall_off + 1.0) / self.o.period).ceil();
        self.slot = -1;
        self.schedule_next();
    }

    fn run(mut self, stop: &AtomicBool, mut sink: BufferSink) -> Gen {
        self.begin();
        let per = SIM_BUF_SAMPLES as f64 / RATE;
        let mut buf = vec![0u8; 2 * SIM_BUF_SAMPLES];
        let mut n: u64 = 0;
        while !stop.load(Ordering::SeqCst) {
            let s0 = n * SIM_BUF_SAMPLES as u64;
            self.fill_buffer(&mut buf, s0);
            sleep_s(self.t0 + (n + 1) as f64 * per - mono_now());
            self.shared
                .sample
                .store(s0 + SIM_BUF_SAMPLES as u64, Ordering::SeqCst);
            sink(&buf);
            n += 1;
        }
        self
    }
}

pub struct SimRadio {
    o: SimOpts,
    shared: Arc<Shared>,
    worker: Worker<Gen>,
}

impl SimRadio {
    /// `opts`: see [`SimOpts::parse`].
    pub fn open(opts: &str, _cfg: &RadioCfg) -> anyhow::Result<SimRadio> {
        let o = SimOpts::parse(opts)?;
        let mut emax = vec![0f32; 2 * emax_samples(RATE)];
        emax_waveform(&mut emax, RATE, EMAX_DEV_HZ);
        let mut modes = vec![0f32; 400];
        let n = modes_waveform(&mut modes, MODES_TEST_FRAME);
        modes.truncate(n);
        let log = if o.log.is_empty() {
            None
        } else {
            let f = OpenOptions::new().create(true).append(true).open(&o.log);
            f.map_err(|e| tracing::warn!("sim: cannot open log {}: {e}", o.log))
                .ok()
        };
        let shared = Arc::new(Shared::default());
        let gen = Gen {
            o: o.clone(),
            shared: Arc::clone(&shared),
            emax,
            modes,
            rng: o.seed.wrapping_mul(2_654_435_761).wrapping_add(1),
            t0: 0.0,
            wall_off: 0.0,
            k0: 0.0,
            next_tx: -1.0,
            slot: -1,
            log,
            modes_sent_1090: 0,
        };
        Ok(SimRadio {
            o,
            shared,
            worker: Worker::new(gen),
        })
    }

    /// Mode S frames sent while on 1090 (valid while stopped).
    pub fn modes_sent_1090(&self) -> Option<u64> {
        self.worker.with_state(|g| g.modes_sent_1090)
    }
}

impl Radio for SimRadio {
    fn name(&self) -> String {
        "sim".into()
    }

    fn tune(&self, band: Band) -> anyhow::Result<()> {
        self.shared
            .garbage_until
            .store(u64::MAX / 2, Ordering::SeqCst);
        sleep_s(self.o.call_ms * 1e-3);
        self.shared.band.store(band as u8, Ordering::SeqCst);
        let now_s = self.shared.sample.load(Ordering::SeqCst);
        let garbage = (self.o.garbage_ms * 1e-3 * RATE) as u64;
        self.shared
            .garbage_until
            .store(now_s + garbage, Ordering::SeqCst);
        Ok(())
    }

    fn start(&self, sink: BufferSink) -> anyhow::Result<()> {
        self.worker
            .start("radio-sim", move |g, stop| g.run(stop, sink))
    }

    fn stop(&self) {
        sleep_s(self.o.stop_hang_s);
        if self.worker.stop() {
            let n = self.modes_sent_1090().unwrap_or(0);
            tracing::info!("sim: {n} Mode S frames sent while on 1090");
        }
    }

    fn stream_ended(&self) -> bool {
        self.worker.ended()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn options() {
        assert_eq!(SimOpts::parse("").expect("empty"), SimOpts::default());
        let o = SimOpts::parse("period=8,,phase=1.5,miss=0.3,seed=7,burst_ms=150,log=/x")
            .expect("valid");
        assert_eq!((o.period, o.phase, o.miss, o.seed), (8.0, 1.5, 0.3, 7));
        assert_eq!(o.log, "/x");
        for bad in [
            "period",
            "period=0.5",
            "miss=1",
            "noise=-1",
            "modes_ms=0",
            "foo=1",
        ] {
            assert!(SimOpts::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn generator_bursts_and_modes() {
        let r =
            SimRadio::open("period=1,jitter=0,noise=0,amp=20", &RadioCfg::default()).expect("open");
        let stats = r.worker.with_state(|g| {
            g.begin();
            let mut buf = vec![0u8; 2 * SIM_BUF_SAMPLES];
            // 1090: one frame every 50 ms = 120000 samples.
            for n in 0..100u64 {
                g.fill_buffer(&mut buf, n * SIM_BUF_SAMPLES as u64);
            }
            let sent = g.modes_sent_1090;
            // 433: put the burst at the start of a buffer.
            g.shared.band.store(Band::B433 as u8, Ordering::SeqCst);
            let s0 = 1000 * SIM_BUF_SAMPLES as u64;
            g.next_tx = s0 as f64;
            g.fill_buffer(&mut buf, s0);
            let peak = buf
                .iter()
                .map(|&b| (f64::from(b) - 127.5).abs())
                .fold(0.0, f64::max);
            (sent, peak, g.next_tx)
        });
        let (sent, peak, next) = stats.expect("idle state");
        assert!((12..=14).contains(&sent), "sent {sent}");
        assert!(peak > 15.0, "peak {peak}");
        assert!(next > 0.0);
    }

    #[test]
    fn streams_logs_and_stops() {
        let log = std::env::temp_dir().join(format!("sdrh_sim_{}.jsonl", std::process::id()));
        let spec = format!("sim:period=1,call_ms=1,miss=0.5,log={}", log.display());
        let r = super::super::open(&spec, &RadioCfg::default()).expect("open");
        assert_eq!(r.name(), "sim");
        let count = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&count);
        r.start(Box::new(move |b: &[u8]| {
            assert_eq!(b.len(), USB_BUF_BYTES);
            c.fetch_add(1, Ordering::SeqCst);
        }))
        .expect("start");
        r.tune(Band::B433).expect("tune");
        let t = mono_now();
        while count.load(Ordering::SeqCst) < 10 && mono_now() - t < 10.0 {
            sleep_s(0.01);
        }
        assert!(!r.stream_ended());
        r.stop();
        r.stop();
        assert!(count.load(Ordering::SeqCst) >= 10);
        let text = std::fs::read_to_string(&log).expect("slot log");
        let first = text.lines().next().expect("a slot line");
        let v: serde_json::Value = serde_json::from_str(first).expect("json");
        assert_eq!(v["slot"], 0);
        assert!(v["t_wall"].as_f64().is_some() && v["sent"].is_boolean());
        let _ = std::fs::remove_file(&log);
    }
}
