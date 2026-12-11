// SPDX-License-Identifier: GPL-3.0-or-later
//! Router tests (ported from tests/test_router.c).

use super::*;
use crate::defaults::{DECIM_FACTOR, FILLER_INITIAL_RMS};
use crate::filler::xorshift;
use rtrb::{Consumer, RingBuffer};

const BUFB: usize = USB_BUF_BYTES;
const DT: f64 = BUFB as f64 / 2.0 / SAMPLE_RATE as f64;

struct Rig {
    r: Router,
    a: Consumer<u8>,
    b: Consumer<u8>,
}

fn rig(cap_a: usize, cap_b: usize) -> Rig {
    let (pa, a) = RingBuffer::new(cap_a);
    let (pb, b) = RingBuffer::new(cap_b);
    let r = Router::new(&Config::default(), Some(pa), pb, Arc::new(RouterCtl::new()));
    Rig { r, a, b }
}

/// Drains a ring; returns the byte count and the first and last byte.
fn drain(c: &mut Consumer<u8>) -> (usize, u8, u8) {
    let Ok(chunk) = c.read_chunk(c.slots()) else {
        return (0, 0, 0);
    };
    let (s1, s2) = chunk.as_slices();
    let first = s1.first().copied().unwrap_or(0);
    let last = s2.last().or(s1.last()).copied().unwrap_or(0);
    let n = chunk.len();
    chunk.commit_all();
    (n, first, last)
}

#[test]
fn byte_counts_exact_over_random_routes() {
    let mut g = rig(1 << 22, 1 << 20);
    let buf = [200u8; BUFB];
    let (mut s, mut now, mut out_a, mut out_b) = (42u32, 0.0, 0, 0);
    for _ in 0..10_000 {
        let rt = [Route::R1090, Route::Blank, Route::R433][(xorshift(&mut s) % 3) as usize];
        let ctl = g.r.ctl().clone();
        ctl.route_from(ctl.seq() + u64::from(xorshift(&mut s) % 3), rt);
        now += DT;
        g.r.process(&buf, now);
        out_a += drain(&mut g.a).0;
        out_b += drain(&mut g.b).0;
    }
    assert_eq!(out_a, 10_000 * BUFB);
    assert_eq!(out_b, 10_000 * BUFB / DECIM_FACTOR);
    let st = g.r.ctl().stats();
    assert_eq!(st.buffers, 10_000);
    assert_eq!(st.buf_1090 + st.buf_433 + st.buf_blank, 10_000);
    assert_eq!(st.dropped_1090 + st.dropped_433 + st.clock_slips, 0);
}

#[test]
fn routes_and_padding_content() {
    let mut g = rig(1 << 20, 1 << 20);
    let buf = [200u8; BUFB];
    let ctl = g.r.ctl().clone();
    let mut now = DT;
    ctl.route_from(0, Route::R1090);
    g.r.process(&buf, now);
    assert_eq!(drain(&mut g.a), (BUFB, 200, 200));
    drain(&mut g.b);
    // 433 from seq+2: next two buffers are BLANK.
    ctl.route_from(ctl.seq() + 2, Route::R433);
    assert_eq!(ctl.route_for(ctl.seq()), Route::Blank);
    assert_eq!(ctl.route_for(ctl.seq() + 2), Route::R433);
    for _ in 0..3 {
        now += DT;
        g.r.process(&buf, now);
        assert_eq!(drain(&mut g.a), (BUFB, PAD_VALUE, PAD_VALUE));
    }
    let st = ctl.stats();
    assert_eq!(st.buf_blank, 2);
    assert_eq!(st.buf_433, 1);
}

#[test]
fn filler_follows_quiet_433() {
    let mut g = rig(1 << 22, 1 << 20);
    let mut s = 1u32;
    // 433 input: noise of about +/-6 LSB.
    let buf: Vec<u8> = (0..BUFB)
        .map(|_| 122 + (xorshift(&mut s) % 12) as u8)
        .collect();
    let ctl = g.r.ctl().clone();
    let mut now = 0.0;
    ctl.route_from(0, Route::R433);
    for _ in 0..20 {
        now += DT;
        g.r.process(&buf, now);
    }
    assert_eq!(ctl.filler_rms(), FILLER_INITIAL_RMS);
    ctl.route_from(0, Route::R1090);
    g.r.process(&buf, now + DT);
    // Averaging 10 inputs (rms 3.45) then gain 3: about 3.45/sqrt(10)*3*k.
    let rms = ctl.filler_rms();
    assert!(rms > 1.5 && rms < 6.0, "rms {rms}");
}

#[test]
fn overflow_counted() {
    let mut g = rig(BUFB, 4096);
    let buf = [127u8; BUFB];
    g.r.process(&buf, DT);
    g.r.process(&buf, 2.0 * DT);
    let st = g.r.ctl().stats();
    assert_eq!(st.dropped_1090, 1);
    assert!(st.dropped_433 >= 1);
    // A dropped write leaves the ring untouched: whole buffers only.
    assert_eq!(drain(&mut g.a).0, BUFB);
    assert_eq!(drain(&mut g.b).0, 2 * 1639);
}

#[test]
fn clock_reset_inserts_padding() {
    let mut g = rig(1 << 23, 1 << 20);
    let buf = [127u8; BUFB];
    let ctl = g.r.ctl().clone();
    ctl.request_clock_reset(0.0);
    ctl.route_from(0, Route::Blank);
    // First buffer arrives 1 s after readsb started.
    g.r.process(&buf, 1.0 + DT);
    let st = ctl.stats();
    assert_eq!(st.clock_slips, 1);
    assert!((st.pad_inserted as f64 - f64::from(SAMPLE_RATE)).abs() <= 2.0);
    let used = g.a.slots() as f64;
    assert!((used - (2.0 * f64::from(SAMPLE_RATE) + BUFB as f64)).abs() <= 4.0);
    // With hopping off, data buffers may be adjusted too.
    ctl.set_hopping(false);
    ctl.route_from(0, Route::R1090);
    g.r.process(&buf, 2.0 + 2.0 * DT);
    assert_eq!(ctl.stats().clock_slips, 2);
}

#[test]
fn skips_buffer_when_ahead() {
    let mut g = rig(1 << 20, 1 << 20);
    let buf = [127u8; BUFB];
    let ctl = g.r.ctl().clone();
    ctl.request_clock_reset(10.0);
    ctl.route_from(0, Route::Blank);
    // Stream is 0.5 s ahead of real time: padding buffers are dropped.
    g.r.process(&buf, 10.0 + DT - 0.5);
    let st = ctl.stats();
    assert_eq!((st.clock_slips, st.bufs_skipped), (1, 1));
    assert_eq!(drain(&mut g.a).0, 0);
}

#[test]
fn disabled_readsb_and_wakeup() {
    let (pb, mut b) = RingBuffer::new(1 << 20);
    let ctl = Arc::new(RouterCtl::default());
    let me = std::thread::current();
    assert!(ctl.consumer_433.set(me).is_ok());
    let mut r = Router::new(&Config::default(), None, pb, ctl.clone());
    let buf = vec![0u8; BUFB + 3];
    r.process(&buf, DT); // oversize, odd length is clamped
                         // First output at sample 0: ceil(16384 / 10).
    assert_eq!(b.slots(), 2 * 1639);
    // The push unparked us, so this returns at once.
    std::thread::park();
    r.process(&buf[..101], 2.0 * DT);
    assert_eq!(ctl.stats().buffers, 2);
    assert_eq!(drain(&mut b).0, 2 * 1639 + 2 * 5);
}
