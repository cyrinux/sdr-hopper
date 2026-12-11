// SPDX-License-Identifier: GPL-3.0-or-later
//! `--record 1090:10s,433:65s --out <prefix>`: writes the raw 2.4 Msps CU8
//! stream across a list of tuning segments to `<prefix>.cu8`, with a JSON
//! sidecar `<prefix>.json` giving the sample index of every retune.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context};
use serde_json::json;
use tracing::info;

use crate::band::Band;
use crate::config::Config;
use crate::defaults::SAMPLE_RATE;
use crate::radio::{self, Radio};
use crate::time::{mono_now, sleep_s};

const MAX_SEGS: usize = 16;
const RING_BYTES: usize = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub band: Band,
    pub secs: f64,
}

/// Parses "1090:10s,433:65s".
pub fn parse_spec(spec: &str) -> Option<Vec<Segment>> {
    let segs: Option<Vec<Segment>> = spec
        .split(',')
        .map(|tok| {
            let (mhz, secs) = tok.trim().split_once(':')?;
            let secs: f64 = secs.strip_suffix('s')?.parse().ok()?;
            let band = match mhz {
                "1090" => Band::B1090,
                "433" => Band::B433,
                _ => return None,
            };
            (secs > 0.0 && secs <= 3600.0).then_some(Segment { band, secs })
        })
        .collect();
    segs.filter(|s| !s.is_empty() && s.len() <= MAX_SEGS)
}

fn writer(
    mut c: rtrb::Consumer<u8>,
    mut out: BufWriter<File>,
    done: &AtomicBool,
) -> std::io::Result<()> {
    loop {
        let n = c.slots();
        if n == 0 {
            if done.load(Ordering::Acquire) {
                return out.flush();
            }
            std::thread::park_timeout(Duration::from_millis(20));
            continue;
        }
        if let Ok(ch) = c.read_chunk(n) {
            let (a, b) = ch.as_slices();
            out.write_all(a)?;
            out.write_all(b)?;
            ch.commit_all();
        }
    }
}

fn run_segments(
    r: &dyn Radio,
    segs: &[Segment],
    bytes: &AtomicU64,
    start: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let mut start = Some(start);
    let mut log = Vec::new();
    for s in segs {
        let before = bytes.load(Ordering::Acquire) / 2;
        let t0 = mono_now();
        let ok = r.tune(s.band).is_ok();
        let dt = mono_now() - t0;
        let after = bytes.load(Ordering::Acquire) / 2;
        log.push(
            json!({"band": s.band.name(), "sample_before": before, "sample_after": after,
            "call_ms": dt * 1e3, "rc": if ok { 0 } else { -1 }, "secs": s.secs}),
        );
        if let Some(f) = start.take() {
            f()?;
        }
        sleep_s(s.secs);
    }
    Ok(log)
}

pub fn record_capture(cfg: &Config, radio_spec: &str, spec: &str, out: &str) -> anyhow::Result<()> {
    let Some(segs) = parse_spec(spec) else {
        bail!("--record needs --out and a spec like 1090:10s,433:65s");
    };
    let data =
        File::create(format!("{out}.cu8")).with_context(|| format!("cannot create {out}.cu8"))?;
    let mut side =
        File::create(format!("{out}.json")).with_context(|| format!("cannot create {out}.json"))?;
    let r = radio::open(radio_spec, &cfg.radio)?;
    let (mut p, c) = rtrb::RingBuffer::<u8>::new(RING_BYTES);
    let done = Arc::new(AtomicBool::new(false));
    let d2 = done.clone();
    let w = std::thread::spawn(move || writer(c, BufWriter::new(data), &d2));
    let bytes = Arc::new(AtomicU64::new(0));
    let dropped = Arc::new(AtomicU64::new(0));
    let (b2, dr2, wt) = (bytes.clone(), dropped.clone(), w.thread().clone());
    let res = run_segments(r.as_ref(), &segs, &bytes, || {
        r.start(Box::new(move |buf: &[u8]| {
            match p.write_chunk_uninit(buf.len()) {
                Ok(ch) => {
                    ch.fill_from_iter(buf.iter().copied());
                    b2.fetch_add(buf.len() as u64, Ordering::Release);
                    wt.unpark();
                }
                Err(_) => {
                    dr2.fetch_add(1, Ordering::Relaxed);
                }
            }
        }))
    });
    r.stop();
    done.store(true, Ordering::Release);
    let wres = w
        .join()
        .map_err(|_| anyhow::anyhow!("writer thread panicked"))?;
    let log = res?;
    let drops = dropped.load(Ordering::Relaxed);
    writeln!(
        side,
        "{}",
        json!({"sample_rate": SAMPLE_RATE, "retunes": log, "dropped_buffers": drops})
    )?;
    wres.context("write error")?;
    info!(
        "recorded {} bytes, {drops} dropped buffers",
        bytes.load(Ordering::Relaxed)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_parsing() {
        let s = parse_spec("1090:10s,433:65s,1090:5.5s").unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(
            s[1],
            Segment {
                band: Band::B433,
                secs: 65.0
            }
        );
        assert!(parse_spec("").is_none());
        assert!(parse_spec("868:1s").is_none());
        assert!(parse_spec("433:0s").is_none());
        assert!(parse_spec("433:10").is_none());
        assert!(parse_spec(&vec!["433:1s"; 17].join(",")).is_none());
    }

    #[test]
    fn records_simulated_stream() {
        let dir = std::env::temp_dir().join(format!("sdrh-rec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("cap").display().to_string();
        record_capture(
            &Config::default(),
            "sim:call_ms=5",
            "1090:0.3s,433:0.3s",
            &out,
        )
        .unwrap();
        let n = std::fs::metadata(format!("{out}.cu8")).unwrap().len();
        assert!(n >= 4 * 32768 && n % 32768 == 0, "{n}");
        let side: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(format!("{out}.json")).unwrap()).unwrap();
        assert_eq!(side["retunes"].as_array().unwrap().len(), 2);
        assert_eq!(side["sample_rate"], 2_400_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
