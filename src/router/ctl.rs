// SPDX-License-Identifier: GPL-3.0-or-later
//! Router control and statistics shared between threads (atomics only).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::thread::Thread;

use crate::defaults::FILLER_INITIAL_RMS;

/// Where one USB buffer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Route {
    /// Data to readsb, filler to rtl_433.
    R1090 = 0,
    /// Padding to readsb, filler to rtl_433 (retune in progress).
    Blank = 1,
    /// Padding to readsb, decimated data to rtl_433.
    R433 = 2,
}

impl Route {
    fn from_bits(b: u64) -> Route {
        match b & 3 {
            0 => Route::R1090,
            2 => Route::R433,
            _ => Route::Blank,
        }
    }
}

/// Snapshot of the router counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RouterStats {
    pub buffers: u64,
    pub buf_1090: u64,
    pub buf_433: u64,
    pub buf_blank: u64,
    pub dropped_1090: u64,
    pub dropped_433: u64,
    pub clock_slips: u64,
    pub pad_inserted: u64,
    pub bufs_skipped: u64,
}

#[derive(Debug, Default)]
struct Counters {
    buffers: AtomicU64,
    buf_1090: AtomicU64,
    buf_433: AtomicU64,
    buf_blank: AtomicU64,
    dropped_1090: AtomicU64,
    dropped_433: AtomicU64,
    clock_slips: AtomicU64,
    pad_inserted: AtomicU64,
    bufs_skipped: AtomicU64,
}

/// Control and statistics shared between the USB thread and the rest of the
/// daemon. Atomics only.
#[derive(Debug)]
pub struct RouterCtl {
    /// `(from_seq << 2) | route`.
    cmd: AtomicU64,
    /// Buffers processed so far.
    pub(super) seq: AtomicU64,
    /// f64 bits: NaN, or a new t0 for the readsb clock.
    pub(super) clock_reset: AtomicU64,
    /// false: padding may be inserted between data buffers.
    pub(super) hopping: AtomicBool,
    /// f64 bits of the filler target RMS.
    pub(super) filler_rms: AtomicU64,
    st: Counters,
    /// readsb writer thread, unparked after every push to its ring.
    pub consumer_1090: OnceLock<Thread>,
    /// rtl_433 writer thread, unparked after every push to its ring.
    pub consumer_433: OnceLock<Thread>,
}

impl Default for RouterCtl {
    fn default() -> Self {
        RouterCtl::new()
    }
}

impl RouterCtl {
    pub fn new() -> RouterCtl {
        RouterCtl {
            cmd: AtomicU64::new(Route::R1090 as u64),
            seq: AtomicU64::new(0),
            clock_reset: AtomicU64::new(f64::NAN.to_bits()),
            hopping: AtomicBool::new(true),
            filler_rms: AtomicU64::new(FILLER_INITIAL_RMS.to_bits()),
            st: Counters::default(),
            consumer_1090: OnceLock::new(),
            consumer_433: OnceLock::new(),
        }
    }

    /// Routes `rt` from buffer number `from_seq` on; buffers before it are
    /// BLANK. `from_seq` 0 applies immediately.
    pub fn route_from(&self, from_seq: u64, rt: Route) {
        self.cmd
            .store((from_seq << 2) | rt as u64, Ordering::Release);
    }

    /// Route that buffer number `seq` will take under the current command.
    pub fn route_for(&self, seq: u64) -> Route {
        let cmd = self.cmd.load(Ordering::Acquire);
        if seq >= cmd >> 2 {
            Route::from_bits(cmd)
        } else {
            Route::Blank
        }
    }

    /// Buffers processed so far (number of the next buffer).
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    /// Restarts readsb clock slaving: sample 0 is at monotonic time `t0`.
    pub fn request_clock_reset(&self, t0: f64) {
        self.clock_reset.store(t0.to_bits(), Ordering::Release);
    }

    pub fn set_hopping(&self, hopping: bool) {
        self.hopping.store(hopping, Ordering::Release);
    }

    /// Filler target RMS per component, in LSB.
    pub fn filler_rms(&self) -> f64 {
        f64::from_bits(self.filler_rms.load(Ordering::Relaxed))
    }

    /// Counter snapshot. Each counter is read atomically, but the set is not
    /// a single atomic snapshot.
    pub fn stats(&self) -> RouterStats {
        let s = &self.st;
        let ld = |a: &AtomicU64| a.load(Ordering::Relaxed);
        RouterStats {
            buffers: ld(&s.buffers),
            buf_1090: ld(&s.buf_1090),
            buf_433: ld(&s.buf_433),
            buf_blank: ld(&s.buf_blank),
            dropped_1090: ld(&s.dropped_1090),
            dropped_433: ld(&s.dropped_433),
            clock_slips: ld(&s.clock_slips),
            pad_inserted: ld(&s.pad_inserted),
            bufs_skipped: ld(&s.bufs_skipped),
        }
    }

    pub(super) fn add(&self, d: &RouterStats) {
        let s = &self.st;
        let add = |a: &AtomicU64, v: u64| {
            if v != 0 {
                a.fetch_add(v, Ordering::Relaxed);
            }
        };
        add(&s.buf_1090, d.buf_1090);
        add(&s.buf_433, d.buf_433);
        add(&s.buf_blank, d.buf_blank);
        add(&s.dropped_1090, d.dropped_1090);
        add(&s.dropped_433, d.dropped_433);
        add(&s.clock_slips, d.clock_slips);
        add(&s.pad_inserted, d.pad_inserted);
        add(&s.bufs_skipped, d.bufs_skipped);
        add(&s.buffers, d.buffers);
    }
}
