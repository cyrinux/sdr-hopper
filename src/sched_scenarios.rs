// SPDX-License-Identifier: GPL-3.0-or-later
//! Scheduler + learner scenarios from PLAN 5.1, run in the simulated world
//! (port of tests/test_sched.c). The printed lines match the C test output.

use super::*;
use crate::learner::{n_lost, TrkState};
use crate::world_sim::{base_cfg, report, stream, Stream, World};

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn world(c: &Config, seed: u64, streams: Vec<Stream>) -> World {
    let mut w = World::new(c, seed);
    w.st = streams;
    w.start_streams();
    w
}

fn ratio(w: &World, i: usize) -> f64 {
    w.decoded[i] as f64 / w.sent[i] as f64
}

#[test]
fn clean_lock_and_precision() {
    let mut w = world(&base_cfg(), 1, vec![stream(30.0, 0.005, 0.0)]);
    let t_lock = w.run_until_lock(0, 600.0).expect("lock");
    // Five arrivals at 3, 33, ..., 123 s (+ latency): lock on the fifth.
    assert!(t_lock > 123.0 && t_lock < 125.0, "t_lock {t_lock}");
    w.run(t_lock + 20.0 * 30.0);
    assert!(near(w.s.dev[0].trk.period, 30.0, 0.001));
    assert_eq!(w.s.dev[0].trk.lost_count, 0);
}

#[test]
fn odd_periods() {
    for (k, p) in [16.0, 47.3, 60.5].into_iter().enumerate() {
        let mut w = world(&base_cfg(), 10 + k as u64, vec![stream(p, 0.005, 0.0)]);
        let t_lock = w.run_until_lock(0, 3600.0).expect("lock");
        assert!(
            t_lock > 0.0 && t_lock < 3.0 + 4.0 * p + 2.0,
            "P {p}: {t_lock}"
        );
        w.run(t_lock + 20.0 * p + 600.0);
        assert!(near(w.s.dev[0].trk.period, p, 0.001));
        assert_eq!(w.s.dev[0].trk.lost_count, 0);
        assert_eq!(w.s.mode, SchedMode::Locked);
    }
}

#[test]
fn misses_lock_on_true_period_200_seeds() {
    let (wrong, lost) = (1..=200u64).fold((0, 0), |(wrong, lost), seed| {
        let mut w = world(&base_cfg(), seed, vec![stream(30.0, 0.02, 0.4)]);
        w.run(7200.0);
        let t = &w.s.dev[0].trk;
        let bad = (t.period - 30.0).abs() > 0.01 || t.st != TrkState::Locked;
        (wrong + u32::from(bad), lost + t.lost_count)
    });
    report(&format!(
        "200 seeds: {wrong} not locked on 30 s after 2 h, {lost} LOST"
    ));
    assert_eq!(wrong, 0);
    assert_eq!(lost, 0);
}

#[test]
fn misses_never_lost_24h() {
    let mut lost = 0;
    let mut duty: f64 = 1.0;
    for seed in 1..=5u64 {
        let mut w = world(&base_cfg(), 1000 + seed, vec![stream(30.0, 0.02, 0.4)]);
        w.run(3600.0);
        w.acct_from = w.now;
        w.run(86400.0 + 3600.0);
        lost += w.s.dev[0].trk.lost_count;
        duty = duty.min(w.duty_1090());
        assert!(
            near(ratio(&w, 0), 0.6, 0.03),
            "seed {seed}: {}",
            ratio(&w, 0)
        );
    }
    report(&format!("24 h x 5: {lost} LOST, worst 1090 duty {duty:.4}"));
    assert_eq!(lost, 0);
    assert!(duty >= 0.95);
}

#[test]
fn drift_and_wander() {
    let c = base_cfg();
    let s = Stream {
        drift_ppm: 100.0,
        wander_ppm_h: 1.0,
        ..stream(30.0, 0.005, 0.0)
    };
    let mut w = world(&c, 7, vec![s]);
    w.run(1800.0);
    w.margin_from = w.now;
    w.run(86400.0);
    let t = &w.s.dev[0].trk;
    report(&format!(
        "drift: max margin {:.3} s, P {:.6}",
        w.max_margin, t.period
    ));
    assert!(near(w.max_margin, c.learner.margin_min_s, 1e-9));
    assert_eq!(t.lost_count, 0);
    assert_eq!(t.misses, 0);
}

#[test]
fn jitter_150ms() {
    let c = base_cfg();
    let mut w = world(&c, 8, vec![stream(30.0, 0.150, 0.0)]);
    assert!(w.run_until_lock(0, 1800.0).is_some());
    w.run(3600.0);
    w.acct_from = w.now;
    w.margin_from = w.now;
    w.run(4.0 * 3600.0);
    let d = &w.s.dev[0];
    let m = d.trk.margin(&d.tp);
    let duty433 = 1.0 - w.duty_1090();
    report(&format!(
        "jitter: margin {m:.3} s, max {:.3}, 433+switch duty {duty433:.4}, decoded {}/{}",
        w.max_margin, w.decoded[0], w.sent[0]
    ));
    assert!(m > 0.3 && m < 1.0);
    assert!(w.max_margin > 0.45 && w.max_margin < 1.2); // widened towards 4 sigma
    assert!(ratio(&w, 0) > 0.97);
    assert!(duty433 <= c.learner.max_433_duty + 1e-9);
    assert_eq!(d.trk.lost_count, 0);
}

#[test]
fn burst_of_misses_keeps_tracking() {
    let s = Stream {
        miss_from: 40,
        miss_to: 52, // 12 consecutive
        ..stream(30.0, 0.01, 0.0)
    };
    let mut w = world(&base_cfg(), 9, vec![s]);
    w.run(3.0 * 3600.0);
    let t = &w.s.dev[0].trk;
    assert_eq!(t.lost_count, 0);
    assert_eq!(t.st, TrkState::Locked);
    assert!(t.misses >= 12);
}

#[test]
fn phase_jump_relocks_fast() {
    let s = Stream {
        jump_at: 1800.0,
        jump_s: 7.0,
        ..stream(30.0, 0.01, 0.0)
    };
    let mut w = world(&base_cfg(), 11, vec![s]);
    w.run(1800.0);
    let hits_before = w.s.dev[0].trk.hits;
    let nl = n_lost(w.s.dev[0].trk.hit_rate);
    w.run(1800.0 + f64::from(nl + 1) * 30.0);
    assert_eq!(w.s.dev[0].trk.lost_count, 1);
    let dec0 = w.decoded[0];
    while w.s.dev[0].trk.st != TrkState::Locked && w.now < 7200.0 {
        w.run(w.now + 1.0);
    }
    assert_eq!(w.s.dev[0].trk.st, TrkState::Locked);
    assert!(w.decoded[0] - dec0 <= 3);
    w.run(w.now + 600.0);
    assert!(w.s.dev[0].trk.hits > hits_before);
    assert!(near(w.s.dev[0].trk.period, 30.0, 0.01));
}

#[test]
fn period_change_relocks() {
    let s = Stream {
        change_at: 1800.0,
        p2: 31.0,
        ..stream(30.0, 0.01, 0.0)
    };
    let mut w = world(&base_cfg(), 12, vec![s]);
    w.run(5400.0);
    let t = &w.s.dev[0].trk;
    assert!(t.lost_count >= 1);
    assert_eq!(t.st, TrkState::Locked);
    assert!(near(t.period, 31.0, 0.01));
}

#[test]
fn alias_detected_by_verify() {
    let s = Stream {
        even_only_until: 400.0,
        ..stream(30.0, 0.01, 0.0)
    };
    let mut w = world(&base_cfg(), 13, vec![s]);
    assert!(w.run_until_lock(0, 600.0).is_some());
    assert!(near(w.s.dev[0].trk.period, 60.0, 0.05)); // locked on the alias first
    w.run(3600.0);
    let t = &w.s.dev[0].trk;
    assert_eq!(t.verify_fails, 1);
    assert_eq!(t.st, TrkState::Locked);
    assert!(near(t.period, 30.0, 0.01));
}

#[test]
fn dead_sensor_backs_off() {
    let s = Stream {
        dead: true,
        ..stream(30.0, 0.01, 0.0)
    };
    let mut w = world(&base_cfg(), 14, vec![s]);
    w.run(700.0);
    assert_eq!(w.s.mode, SchedMode::Backoff);
    w.run(1600.0);
    assert_eq!(w.s.mode, SchedMode::Search);
    w.acct_from = 0.0;
    w.t_1090 = 0.0;
    w.t_433 = 0.0;
    w.t_switching = 0.0;
    w.run(1600.0 + 6.0 * 1500.0);
    report(&format!("dead sensor: 1090 duty {:.3}", w.duty_1090()));
    assert!(w.duty_1090() >= 0.59);
}

#[test]
fn two_devices() {
    let mut c = base_cfg();
    let second = crate::config::TrackCfg {
        id: Some(99),
        ..c.track[0].clone()
    };
    c.track.push(second);
    let s1 = Stream {
        phase: 11.0,
        ..stream(47.0, 0.01, 0.1)
    };
    let mut w = world(&c, 15, vec![stream(30.0, 0.01, 0.1), s1]);
    w.run(3600.0);
    w.acct_from = w.now;
    w.run(4.0 * 3600.0);
    let (t0, t1) = (&w.s.dev[0].trk, &w.s.dev[1].trk);
    assert!(t0.st == TrkState::Locked && t1.st == TrkState::Locked);
    assert!(near(t0.period, 30.0, 0.01));
    assert!(near(t1.period, 47.0, 0.01));
    let duty433 = 1.0 - w.duty_1090();
    report(&format!(
        "two devices: 433+switch duty {duty433:.4}, decoded {}/{} and {}/{}",
        w.decoded[0], w.sent[0], w.decoded[1], w.sent[1]
    ));
    assert!(duty433 <= c.learner.max_433_duty);
    assert!(ratio(&w, 0) > 0.85);
    assert!(ratio(&w, 1) > 0.85);
}
