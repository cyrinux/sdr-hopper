// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-buffer routing of the 2.4 Msps stream. It runs in the USB callback:
//! it never blocks, never allocates after construction and never takes a
//! lock. Every buffer produces exactly one buffer's worth of samples for
//! readsb (data or padding) and the matching decimated count for rtl_433
//! (decimated data or filler), so both children see continuous real time.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread::Thread;

use rtrb::Producer;

use crate::clockslave::ClockSlave;
use crate::config::Config;
use crate::defaults::{DECIM_FACTOR, PAD_VALUE, SAMPLE_RATE, USB_BUF_BYTES};
use crate::filler::{cu8_rms, Filler};
use crate::fir::Decimator;

mod ctl;
pub use ctl::{Route, RouterCtl, RouterStats};

const FILLER_SEED: u32 = 0x5eed_1234;
const OUT433_BYTES: usize = 2 * (USB_BUF_BYTES / 2 / DECIM_FACTOR + 2);

/// Writes `data` whole or not at all (like the C `ring_put`), then wakes the
/// registered consumer. Returns false when it did not fit.
fn put(p: &mut Producer<u8>, data: &[u8], consumer: &OnceLock<Thread>) -> bool {
    match p.write_chunk_uninit(data.len()) {
        Ok(chunk) => {
            chunk.fill_from_iter(data.iter().copied());
            if let Some(t) = consumer.get() {
                t.unpark();
            }
            true
        }
        Err(_) => false,
    }
}

/// The USB-thread side. All buffers are allocated in [`Router::new`].
pub struct Router {
    ctl: Arc<RouterCtl>,
    last: Route,
    dec: Decimator,
    fill: Filler,
    cs: ClockSlave,
    to_readsb: Option<Producer<u8>>,
    to_rtl433: Producer<u8>,
    pad: Box<[u8]>,
    out433: Box<[u8]>,
}

impl Router {
    /// `to_readsb` is `None` when readsb is disabled.
    pub fn new(
        cfg: &Config,
        to_readsb: Option<Producer<u8>>,
        to_rtl433: Producer<u8>,
        ctl: Arc<RouterCtl>,
    ) -> Router {
        Router {
            ctl,
            last: Route::R1090,
            dec: Decimator::new(cfg.rtl433.digital_gain),
            fill: Filler::new(cfg.rtl433.filler, FILLER_SEED),
            cs: ClockSlave::new(
                f64::from(SAMPLE_RATE),
                f64::from(cfg.radio.clock_slip_ms) / 1000.0,
            ),
            to_readsb,
            to_rtl433,
            pad: vec![PAD_VALUE; USB_BUF_BYTES].into_boxed_slice(),
            out433: vec![0u8; OUT433_BYTES].into_boxed_slice(),
        }
    }

    pub fn ctl(&self) -> &Arc<RouterCtl> {
        &self.ctl
    }

    /// Routes one buffer received at monotonic time `now`. Buffers longer
    /// than `USB_BUF_BYTES` or of odd length are truncated.
    pub fn process(&mut self, buf: &[u8], now: f64) {
        let seq = self.ctl.seq();
        let rt = self.ctl.route_for(seq);
        let len = buf.len().min(self.pad.len()) & !1;
        let buf = &buf[..len];
        let mut st = RouterStats {
            buffers: 1,
            buf_1090: u64::from(rt == Route::R1090),
            buf_433: u64::from(rt == Route::R433),
            buf_blank: u64::from(rt == Route::Blank),
            ..RouterStats::default()
        };
        if self.to_readsb.is_some() {
            self.feed_readsb(rt, buf, now, &mut st);
        }
        self.feed_rtl433(rt, buf, &mut st);
        self.last = rt;
        self.ctl.add(&st);
        self.ctl.seq.store(seq + 1, Ordering::Release);
    }

    fn put_padding(&mut self, mut samples: usize, st: &mut RouterStats) {
        let Some(p) = self.to_readsb.as_mut() else {
            return;
        };
        while samples > 0 {
            let n = samples.min(self.pad.len() / 2);
            if put(p, &self.pad[..2 * n], &self.ctl.consumer_1090) {
                self.cs.commit(n);
            } else {
                st.dropped_1090 += 1;
            }
            st.pad_inserted += n as u64;
            samples -= n;
        }
    }

    fn feed_readsb(&mut self, rt: Route, buf: &[u8], now: f64, st: &mut RouterStats) {
        let t0 = f64::from_bits(
            self.ctl
                .clock_reset
                .swap(f64::NAN.to_bits(), Ordering::AcqRel),
        );
        if !t0.is_nan() {
            self.cs.reset(t0);
        }
        let n = buf.len() / 2;
        let may_adjust = rt != Route::R1090 || !self.ctl.hopping.load(Ordering::Acquire);
        let slips = self.cs.slips();
        let a = self.cs.step(now, n, may_adjust);
        st.clock_slips += self.cs.slips() - slips;
        self.put_padding(a.pad_before, st);
        if a.skip {
            st.bufs_skipped += 1;
            return;
        }
        let Some(p) = self.to_readsb.as_mut() else {
            return;
        };
        let data = if rt == Route::R1090 {
            buf
        } else {
            &self.pad[..buf.len()]
        };
        if put(p, data, &self.ctl.consumer_1090) {
            self.cs.commit(n);
        } else {
            st.dropped_1090 += 1;
        }
    }

    fn feed_rtl433(&mut self, rt: Route, buf: &[u8], st: &mut RouterStats) {
        let n = buf.len() / 2;
        let n_out = if rt == Route::R433 {
            let n_out = self.dec.process(buf, &mut self.out433);
            self.fill.observe(cu8_rms(&self.out433[..2 * n_out]));
            n_out
        } else {
            if self.last == Route::R433 {
                self.fill.window_end();
                self.ctl
                    .filler_rms
                    .store(self.fill.rms().to_bits(), Ordering::Relaxed);
            }
            let n_out = self.dec.skip(n);
            self.fill.generate(&mut self.out433[..2 * n_out]);
            n_out
        };
        if !put(
            &mut self.to_rtl433,
            &self.out433[..2 * n_out],
            &self.ctl.consumer_433,
        ) {
            st.dropped_433 += 1;
        }
    }
}

#[cfg(test)]
mod tests;
