// SPDX-License-Identifier: GPL-3.0-or-later
//! `--bench-retune N`: alternate 1090/433 while streaming and measure the
//! retune call time, the buffers needed for the power to settle, and stream
//! gaps. Prints one JSON summary on stdout; `SDRH_BENCH_TRACE=<file>` adds a
//! per-buffer CSV trace.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context};
use serde_json::json;
use tracing::warn;

use crate::band::Band;
use crate::config::Config;
use crate::defaults::USB_BUF_BYTES;
use crate::radio;
use crate::time::{mono_now, sleep_s};

const MAX_BUFS: usize = 400_000;
const DWELL_S: f64 = 0.25;
const REF_FROM: usize = 12;
const REF_TO: usize = 30;
const SETTLE_MAX: usize = 12;
const SETTLE_DB: f64 = 1.5;

#[derive(Debug, Clone, Copy, Default)]
struct BufStat {
    pwr_db: f32,
    t: f64,
}

#[derive(Debug, Clone, Copy)]
struct Retune {
    to: Band,
    seq_before: u64,
    seq_after: u64,
    call_s: f64,
    ok: bool,
}

/// Mean power of a CU8 buffer in dB (relative to 1 LSB²).
pub fn power_db(b: &[u8]) -> f32 {
    let acc: f64 = b.iter().map(|&v| (f64::from(v) - 127.5).powi(2)).sum();
    (10.0 * (acc / b.len().max(1) as f64 + 1e-9).log10()) as f32
}

/// Percentile by rank (`p` in 0..=1), NaN for an empty set.
pub fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let i = ((p * s.len() as f64).ceil() as isize - 1).clamp(0, s.len() as isize - 1);
    s[i as usize]
}

fn settle(bufs: &[BufStat], after: usize) -> Option<usize> {
    if after + REF_TO >= bufs.len() {
        return None;
    }
    let refs: Vec<f64> = bufs[after + REF_FROM..after + REF_TO]
        .iter()
        .map(|b| f64::from(b.pwr_db))
        .collect();
    let med = pct(&refs, 0.5);
    let ok =
        |k: usize| (0..3).all(|j| (f64::from(bufs[after + k + j].pwr_db) - med).abs() < SETTLE_DB);
    Some((0..=SETTLE_MAX).find(|&k| ok(k)).unwrap_or(SETTLE_MAX + 1))
}

fn report(
    bufs: &[BufStat],
    rs: &[Retune],
    elapsed: f64,
    end: u64,
    short: u64,
) -> serde_json::Value {
    let calls: Vec<f64> = rs.iter().map(|r| r.call_s * 1e3).collect();
    let settles: Vec<usize> = rs
        .iter()
        .filter_map(|r| settle(bufs, r.seq_after as usize))
        .collect();
    let s: Vec<f64> = settles.iter().map(|&k| k as f64).collect();
    let gap = bufs.windows(2).map(|w| w[1].t - w[0].t).fold(0.0, f64::max);
    json!({
        "retunes": rs.len(),
        "errors": rs.iter().filter(|r| !r.ok).count(),
        "call_ms": {"p50": pct(&calls, 0.5), "p90": pct(&calls, 0.9), "p99": pct(&calls, 0.99), "max": pct(&calls, 1.0)},
        "settle_buffers": {"p50": pct(&s, 0.5), "p90": pct(&s, 0.9), "p99": pct(&s, 0.99), "max": pct(&s, 1.0),
            "unsettled": settles.iter().filter(|&&k| k > SETTLE_MAX).count()},
        "buffers": end,
        "short_buffers": short,
        "max_gap_ms": gap * 1e3,
        "effective_rate": end as f64 * USB_BUF_BYTES as f64 / 2.0 / elapsed,
    })
}

fn write_trace(path: &str, bufs: &[BufStat], rs: &[Retune]) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    for (i, r) in rs.iter().enumerate() {
        writeln!(
            f,
            "R,{i},{},{},{},{:.3},{}",
            r.to.name(),
            r.seq_before,
            r.seq_after,
            r.call_s * 1e3,
            i32::from(!r.ok)
        )?;
    }
    for (s, b) in bufs.iter().enumerate() {
        writeln!(f, "B,{s},{:.6},{:.2}", b.t, b.pwr_db)?;
    }
    f.flush()
}

fn run_retunes(r: &dyn radio::Radio, seq: &AtomicU64, n: usize) -> Vec<Retune> {
    (0..n)
        .map(|i| {
            let to = if i % 2 == 0 { Band::B433 } else { Band::B1090 };
            let seq_before = seq.load(Ordering::Acquire);
            let t0 = mono_now();
            let res = r.tune(to);
            let call_s = mono_now() - t0;
            if let Err(e) = &res {
                warn!("retune {i} to {} failed: {e:#}", to.name());
            }
            let seq_after = seq.load(Ordering::Acquire);
            sleep_s(DWELL_S);
            Retune {
                to,
                seq_before,
                seq_after,
                call_s,
                ok: res.is_ok(),
            }
        })
        .collect()
}

pub fn bench_retune(cfg: &Config, radio_spec: &str, n: usize) -> anyhow::Result<()> {
    if !(2..=100_000).contains(&n) {
        bail!("--bench-retune needs 2..100000");
    }
    let r = radio::open(radio_spec, &cfg.radio)?;
    let bufs = Arc::new(Mutex::new(Vec::with_capacity(MAX_BUFS)));
    let seq = Arc::new(AtomicU64::new(0));
    let short = Arc::new(AtomicU64::new(0));
    r.tune(Band::B1090).context("initial tuning failed")?;
    let (b2, s2, sh2) = (bufs.clone(), seq.clone(), short.clone());
    r.start(Box::new(move |b: &[u8]| {
        if b.len() != USB_BUF_BYTES {
            sh2.fetch_add(1, Ordering::Relaxed);
        }
        let mut v = b2.lock().unwrap_or_else(|e| e.into_inner());
        if v.len() < MAX_BUFS {
            v.push(BufStat {
                pwr_db: power_db(b),
                t: mono_now(),
            });
        }
        s2.fetch_add(1, Ordering::Release);
    }))?;
    let t0 = mono_now();
    sleep_s(1.0);
    let rs = run_retunes(r.as_ref(), &seq, n);
    r.stop();
    let v = bufs.lock().unwrap_or_else(|e| e.into_inner());
    let summary = report(
        &v,
        &rs,
        mono_now() - t0,
        seq.load(Ordering::Acquire),
        short.load(Ordering::Relaxed),
    );
    println!("{summary}");
    if let Ok(path) = std::env::var("SDRH_BENCH_TRACE") {
        write_trace(&path, &v, &rs).with_context(|| format!("cannot write trace {path}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_and_power() {
        let v = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(pct(&v, 0.5), 3.0);
        assert_eq!(pct(&v, 1.0), 5.0);
        assert_eq!(pct(&v, 0.0), 1.0);
        assert!(pct(&[], 0.5).is_nan());
        assert!((power_db(&[127, 128]) - (10.0 * 0.25f64.log10()) as f32).abs() < 1e-4);
    }

    #[test]
    fn settle_finds_first_stable_buffer() {
        let mut b: Vec<BufStat> = (0..40)
            .map(|i| BufStat {
                pwr_db: 10.0,
                t: f64::from(i),
            })
            .collect();
        b[0].pwr_db = 30.0;
        b[1].pwr_db = 20.0;
        assert_eq!(settle(&b, 0), Some(2));
        assert_eq!(settle(&b, 20), None);
    }

    #[test]
    fn bench_on_simulated_radio() {
        let c = Config::default();
        bench_retune(&c, "sim:call_ms=5", 4).unwrap();
        assert!(bench_retune(&c, "sim", 1).is_err());
    }
}
