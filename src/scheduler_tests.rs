// SPDX-License-Identifier: GPL-3.0-or-later
//! Unit tests of the scheduler (from tests/test_learner.c and test_sched.c).

use super::*;
use crate::acquire::AcqResult;
use crate::config::TrackCfg;
use crate::world_sim::base_cfg;

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn acq(phi: f64, sigma: f64) -> AcqResult {
    AcqResult {
        period: 30.0,
        phi,
        sigma,
        span: 4,
        n: 5,
    }
}

fn lock(s: Sched, i: usize, a: &AcqResult, now: f64) -> Sched {
    let mut s = s;
    s.dev[i].trk = s.dev[i].trk.lock(a, now);
    s
}

#[test]
fn duty_cap_shrinks_margins() {
    let mut c = base_cfg();
    c.learner.max_433_duty = 0.05;
    c.track[0].burst_ms = 400;
    let mut s = lock(Sched::new(&c, 0.0), 0, &acq(100.0, 0.15), 100.0);
    s.dev[0].trk.sm = 0.2; // natural margin 4*sqrt(0.15^2+0.2^2) = 1.0 s
    let s = s.set_t_switch(0.1);
    // 0.05*30 = 1.5 s = 0.4 + 2m + 0.03 + 0.2 -> m = 0.435
    assert!(near(s.margin_caps()[0], 0.435, 1e-9));
    let s = s.tick(101.0);
    assert_eq!(s.mode, SchedMode::Locked);
    assert!(near(s.planned_duty(), 0.05, 1e-9));
}

fn two_track_cfg() -> Config {
    let mut c = base_cfg();
    c.track[0].burst_ms = 400;
    let second = TrackCfg {
        id: Some(5),
        ..c.track[0].clone()
    };
    c.track.push(second);
    c
}

#[test]
fn want_follows_windows_and_merges() {
    let c = two_track_cfg();
    let s = Sched::new(&c, 0.0).set_t_switch(0.1);
    let s = lock(s, 0, &acq(100.0, 0.01), 100.5);
    let s = lock(s, 1, &acq(100.8, 0.01), 100.5).tick(101.0);
    assert_eq!(s.mode, SchedMode::Locked);
    // Windows: [129.25-0.1, 130.18] and [130.05-0.1, 130.98]: merged.
    let w = s.want(110.0);
    assert_eq!(w.band, Band::B1090);
    assert!(near(w.until, 111.0, 1e-9)); // re-evaluated every second
    let w = s.want(129.0);
    assert_eq!(w.band, Band::B1090);
    assert!(near(w.until, 129.15, 1e-9));
    assert_eq!(s.want(129.2).band, Band::B433);
    let w = s.want(130.5); // inside the merged part
    assert_eq!(w.band, Band::B433);
    assert!(near(w.until, 130.98, 1e-9));
    assert_eq!(s.want(131.0).band, Band::B1090);
    // Early return: the events for device 0 and 1 arrive, windows move on.
    let s = s.on_event(0, 129.95).on_event(1, 130.75);
    assert_eq!(s.want(130.8).band, Band::B1090);
}

#[test]
fn override_modes() {
    let c = base_cfg();
    let s = Sched::new(&c, 0.0);
    assert_eq!(s.mode, SchedMode::Search);
    assert_eq!(s.want(0.0).band, Band::B433);
    let s = s.set_override(RunMode::AdsbOnly, 1.0);
    assert_eq!(s.mode, SchedMode::Fixed1090);
    assert_eq!(s.want(1.0).band, Band::B1090);
    assert_eq!(s.planned_duty(), 0.0);
    let s = s.set_override(RunMode::Rtl433Only, 2.0);
    assert_eq!(s.mode, SchedMode::Fixed433);
    assert_eq!(s.planned_duty(), 1.0);
    let s = s.set_override(RunMode::Auto, 3.0);
    assert_eq!(s.mode, SchedMode::Search);
    assert_eq!(s.search_since, 3.0);
    assert_eq!(SchedMode::Backoff.name(), "backoff");
    let names: Vec<&str> = [
        SchedMode::Search,
        SchedMode::Locked,
        SchedMode::Verify,
        SchedMode::Fixed1090,
        SchedMode::Fixed433,
    ]
    .iter()
    .map(|m| m.name())
    .collect();
    assert_eq!(
        names,
        ["search", "locked", "verify", "adsb_only", "rtl433_only"]
    );
    let s = s.on_event(7, 4.0); // out-of-range device is ignored
    assert_eq!(s.mode, SchedMode::Search);
}

#[test]
fn search_backs_off_then_retries() {
    let c = base_cfg();
    let s = Sched::new(&c, 0.0).tick(599.0);
    assert_eq!(s.mode, SchedMode::Search);
    let s = s.tick(600.0);
    assert_eq!(s.mode, SchedMode::Backoff);
    assert_eq!(s.backoff_until, 1500.0);
    let w = s.want(1499.5);
    assert_eq!(w.band, Band::B1090);
    assert_eq!(w.until, 1500.0);
    assert_eq!(s.planned_duty(), 0.0);
    let s = s.tick(1500.0);
    assert_eq!(s.mode, SchedMode::Search);
    assert_eq!(s.search_since, 1500.0);
}

#[test]
fn verify_after_new_lock() {
    let c = base_cfg();
    let s = lock(Sched::new(&c, 0.0), 0, &acq(100.0, 0.01), 100.5).tick(101.0);
    assert_eq!(s.mode, SchedMode::Locked);
    assert_eq!(s.next_verify, 100.5 + VERIFY_AFTER_LOCK_S);
    let s = s.tick(400.6);
    assert_eq!(s.mode, SchedMode::Verify);
    assert!(near(
        s.verify_until,
        400.6 + VERIFY_DWELL_PERIODS * 30.0,
        1e-6
    ));
    assert!(near(s.next_verify, 400.6 + c.learner.verify_every_s, 1e-9));
    assert_eq!(s.planned_duty(), 1.0);
    let w = s.want(400.6);
    assert_eq!(w.band, Band::B433);
    assert!(near(w.until, 401.6, 1e-9));
    // Still verifying until the dwell ends, then back to hopping.
    assert_eq!(s.clone().tick(420.0).mode, SchedMode::Verify);
    assert_eq!(s.tick(467.0).mode, SchedMode::Locked);
}

#[test]
fn no_verify_when_disabled() {
    let mut c = base_cfg();
    c.learner.verify_every_s = 0.0;
    let s = lock(Sched::new(&c, 0.0), 0, &acq(100.0, 0.01), 100.5).tick(500.0);
    assert_eq!(s.mode, SchedMode::Locked);
}

#[test]
fn optional_device_does_not_block() {
    let mut c = base_cfg();
    c.track[0].required = false;
    let s = Sched::new(&c, 0.0);
    assert_eq!(s.mode, SchedMode::Locked);
    // Nothing tracking: no window, 1090 for the next second.
    let w = s.want(5.0);
    assert_eq!(w.band, Band::B1090);
    assert_eq!(w.until, 6.0);
    assert_eq!(s.planned_duty(), 0.0);
}
