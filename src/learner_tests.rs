// SPDX-License-Identifier: GPL-3.0-or-later
//! Unit tests of the tracker (port of tests/test_learner.c).

use super::*;

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn params() -> TrkParams {
    TrkParams::new(&LearnerCfg::default(), 100, 400)
}

fn acq(phi: f64) -> AcqResult {
    AcqResult {
        period: 30.0,
        phi,
        sigma: 0.01,
        span: 4,
        n: 5,
    }
}

fn locked() -> Tracker {
    Tracker::new().lock(&acq(1000.0), 1000.5)
}

#[test]
fn n_lost_formula() {
    assert_eq!(n_lost(0.6), 16);
    assert_eq!(n_lost(0.98), 16); // floor
    assert_eq!(n_lost(0.3), 39);
    assert_eq!(n_lost(0.1), 40);
    assert_eq!(n_lost(0.0), 40);
    assert_eq!(n_lost(1.0), 16);
    assert_eq!(n_lost(f64::NAN), 16);
}

#[test]
fn window_arithmetic() {
    let p = params();
    let t = locked();
    assert!(near(t.phi, 1030.0, 1e-9));
    let w = t.window(&p, 0, f64::INFINITY);
    assert!(near(w.margin, 0.25, 1e-12)); // 4*sqrt(0.03^2+0.05^2) = 0.233 -> min
    assert!(near(w.open, 1030.0 - 0.1 - 0.4 - 0.25, 1e-9));
    assert!(near(w.close, 1030.0 - 0.1 + 0.25 + 0.03, 1e-9));
    assert!(near(w.deadline, w.close + 0.1 + 0.15, 1e-9));
    let w1 = t.window(&p, 1, 0.1);
    assert!(near(w1.margin, 0.1, 1e-12));
    assert!(near(w1.open, 1060.0 - 0.5 - 0.1, 1e-9));
}

#[test]
fn hit_updates_and_early_advance() {
    let p = params();
    let t = locked().on_event(&p, 1030.05, false);
    assert_eq!(t.hits, 1);
    assert!(t.phi > 1060.0 && t.phi < 1060.1);
    assert!(t.period > 30.0);
    // Duplicate within 2 s is ignored.
    assert_eq!(t.on_event(&p, 1031.0, false).hits, 1);
    // Unattributable event outside verification changes nothing.
    let u = t.on_event(&p, 1045.0, false);
    assert_eq!(u.hits, 1);
    assert_eq!(u.st, TrkState::Locked);
    // Same event while verifying: lattice wrong.
    let v = t.on_event(&p, 1045.0, true);
    assert_eq!(v.st, TrkState::Search);
    assert_eq!(v.p_old, 0.0);
    assert_eq!(v.verify_fails, 1);
    assert_eq!(v.n_arr, 1);
    assert_eq!(v.arrivals(), &[1045.0]);
    // Non-finite times are ignored.
    assert_eq!(t.on_event(&p, f64::NAN, true), t);
}

#[test]
fn big_residual_run_loses() {
    let p = params();
    let t = (0..3).fold(locked(), |t, _| {
        let m = t.margin(&p);
        t.on_event(&p, t.phi + m + 0.1, false)
    });
    assert_eq!(t.st, TrkState::Search);
    assert_eq!(t.lost_count, 1);
    assert!(t.p_old > 29.0 && t.p_old < 31.0);
}

#[test]
fn search_collects_and_locks() {
    let p = params();
    let t = [0.0, 90.0, 150.0, 180.0]
        .iter()
        .fold(Tracker::new(), |t, &z| t.on_event(&p, z, false));
    assert_eq!(t.st, TrkState::Search);
    assert_eq!(t.n_arr, 4);
    let t = t.on_event(&p, 210.0, false);
    assert_eq!(t.st, TrkState::Locked);
    assert!(near(t.period, 30.0, 0.05));
    assert!(t.phi > 210.0);
    assert_eq!(t.locked_at, 210.0);
}

#[test]
fn search_keeps_only_recent_arrivals() {
    let p = params();
    // Off-lattice arrivals never lock; the buffer keeps the last ACQ_KEEP.
    let times: Vec<f64> = (0..ACQ_KEEP + 4)
        .map(|i| i as f64 * 17.0 + (i * i) as f64 * 1.3)
        .collect();
    let t = times
        .iter()
        .fold(Tracker::new(), |t, &z| t.on_event(&p, z, false));
    assert_eq!(t.st, TrkState::Search);
    assert_eq!(t.arrivals(), &times[4..]);
}

#[test]
fn lock_rejects_bad_results() {
    let bad = AcqResult {
        period: 0.0,
        ..acq(1000.0)
    };
    assert_eq!(Tracker::new().lock(&bad, 1000.5), Tracker::new());
    assert_eq!(
        Tracker::new().lock(&acq(1000.0), f64::INFINITY),
        Tracker::new()
    );
    let zero_span = AcqResult {
        span: 0,
        ..acq(1000.0)
    };
    let t = Tracker::new().lock(&zero_span, 1000.5);
    assert!(near(t.hit_rate, 1.0, 0.0)); // 5 / (1 + 1) clamped
}

fn cov() -> [[f64; 2]; 2] {
    [[0.0004, 0.0], [0.0, 1e-8]]
}

fn snap(period: f64, phi: f64, cov: [[f64; 2]; 2], age: f64) -> Snapshot {
    Snapshot {
        period,
        phi,
        cov,
        sm: 0.03,
        hit_rate: 0.9,
        age,
    }
}

#[test]
fn restore_ages() {
    let p = params();
    // Saved 1 h ago with phi in the past: advanced to the next slot.
    let t = Tracker::restore(&snap(30.0, 5000.0 - 3600.0, cov(), 3600.0), &p, 5000.0);
    assert_eq!(t.st, TrkState::Tentative);
    assert!(t.phi > 5000.0 && t.phi <= 5030.0);
    assert!(t.cov[0][0] > 0.0004);
    // Tentative: a hit locks.
    assert_eq!(t.on_event(&p, t.phi + 0.02, false).st, TrkState::Locked);
    // Tentative: six misses fall back to search with the old period.
    let m = t.on_tick(&p, t.phi + 6.0 * 30.0 + 1.0);
    assert_eq!(m.st, TrkState::Search);
    assert!(near(m.p_old, 30.0, 1e-9));
    // 30 h: too old, search with fast relock.
    let o = Tracker::restore(&snap(30.0, 0.0, cov(), 30.0 * 3600.0), &p, 5000.0);
    assert_eq!(o.st, TrkState::Search);
    assert_eq!(o.p_old, 30.0);
    let o = o.on_event(&p, 6000.0, false).on_event(&p, 6030.05, false);
    assert_eq!(o.st, TrkState::Locked);
    // Uncertainty too large for margin_max: search.
    let big = [[1.0, 0.0], [0.0, 0.0]];
    let b = Tracker::restore(&snap(30.0, 4990.0, big, 10.0), &p, 5000.0);
    assert_eq!(b.st, TrkState::Search);
    // Invalid saved period or age: fresh tracker.
    let zero = Snapshot {
        sm: 0.0,
        hit_rate: 0.0,
        ..snap(0.5, 0.0, cov(), 1.0)
    };
    assert_eq!(Tracker::restore(&zero, &p, 1.0).p_old, 0.0);
    let neg_age = Snapshot {
        period: 30.0,
        age: -1.0,
        ..zero
    };
    assert_eq!(Tracker::restore(&neg_age, &p, 1.0).st, TrkState::Search);
    assert_eq!(TrkState::Tentative.name(), "tentative");
    assert_eq!(TrkState::Search.name(), "search");
    assert_eq!(TrkState::Locked.name(), "locked");
}

#[test]
fn restore_rejects_non_finite() {
    let p = params();
    let nan_phi = snap(30.0, f64::NAN, cov(), 10.0);
    assert_eq!(Tracker::restore(&nan_phi, &p, 5000.0), Tracker::new());
    let nan_cov = snap(30.0, 4990.0, [[f64::NAN, 0.0], [0.0, 0.0]], 10.0);
    assert_eq!(Tracker::restore(&nan_cov, &p, 5000.0), Tracker::new());
    let inf_sm = Snapshot {
        sm: f64::INFINITY,
        ..snap(30.0, 4990.0, cov(), 10.0)
    };
    assert_eq!(Tracker::restore(&inf_sm, &p, 5000.0), Tracker::new());
    // Phase in the future stays where it is.
    let ahead = Tracker::restore(&snap(30.0, 5010.0, cov(), 10.0), &p, 5000.0);
    assert_eq!(ahead.phi, 5010.0);
}
