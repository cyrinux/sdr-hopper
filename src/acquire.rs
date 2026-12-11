// SPDX-License-Identifier: GPL-3.0-or-later
//! Acquisition: find the transmission lattice (period, phase) from a handful
//! of arrival times that may have gaps (missed slots). Pure functions.

use crate::config::LearnerCfg;
use crate::defaults::{ACQ_REFIT_ROUNDS, FAST_RELOCK_MAX_SLOTS, FAST_RELOCK_TOL_S};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcqResult {
    pub period: f64,
    /// Fitted arrival time of the last arrival's slot.
    pub phi: f64,
    /// RMS residual.
    pub sigma: f64,
    /// Slots between the first and the last arrival.
    pub span: i64,
    /// Arrivals used.
    pub n: usize,
}

/// `t = a + b * n`, with the residuals of the fit.
#[derive(Debug, Clone, Copy)]
struct LineFit {
    a: f64,
    b: f64,
    rms: f64,
    max: f64,
}

/// Slot index of `ti` relative to `t0` for period `p` (C `lround`).
fn slot(ti: f64, t0: f64, p: f64) -> i64 {
    ((ti - t0) / p).round() as i64
}

/// Fits `t_i = a + b * n_i` with `n_i = round((t_i - t_0) / P)`. `None` when
/// two arrivals fall in one slot or the system is degenerate.
fn fit_once(t: &[f64], p: f64) -> Option<LineFit> {
    let t0 = t[0];
    let ks: Vec<i64> = t.iter().map(|&ti| slot(ti, t0, p)).collect();
    if ks.windows(2).any(|w| w[1] <= w[0]) {
        return None;
    }
    let n = t.len() as f64;
    let (sn, st, snn, snt) =
        ks.iter()
            .zip(t)
            .fold((0.0, 0.0, 0.0, 0.0), |(sn, st, snn, snt), (&k, &ti)| {
                let k = k as f64;
                (sn + k, st + ti, snn + k * k, snt + k * ti)
            });
    let den = n * snn - sn * sn;
    if den <= 0.0 {
        return None;
    }
    let b = (n * snt - sn * st) / den;
    let a = (st - b * sn) / n;
    let (ss, max) = ks
        .iter()
        .zip(t)
        .fold((0.0, 0.0_f64), |(ss, max), (&k, &ti)| {
            let r = ti - (a + b * k as f64);
            (ss + r * r, max.max(r.abs()))
        });
    Some(LineFit {
        a,
        b,
        rms: (ss / n).sqrt(),
        max,
    })
}

fn try_period(t: &[f64], p0: f64, c: &LearnerCfg) -> Option<AcqResult> {
    let (p, fit) = (0..ACQ_REFIT_ROUNDS).try_fold((p0, None), |(p, _), _| {
        let f = fit_once(t, p)?;
        (f.b > 0.0).then_some((f.b, Some(f)))
    })?;
    let f = fit?;
    let bad = f.rms > c.acq_sigma_s
        || f.max > 3.0 * c.acq_sigma_s
        || p < c.period_min_s
        || p > c.period_max_s
        || !(f.rms.is_finite() && p.is_finite());
    if bad {
        return None;
    }
    let last = slot(t[t.len() - 1], t[0], p);
    Some(AcqResult {
        period: p,
        phi: f.a + f.b * last as f64,
        sigma: f.rms,
        span: last,
        n: t.len(),
    })
}

/// Least-squares lattice fit. `t`: ascending arrival times, at least two.
/// Tries `P = d_min / k` for k = 1, 2, ... and keeps the largest period that
/// fits every arrival within `acq_sigma` (RMS) and `3 * acq_sigma` (max).
pub fn fit(t: &[f64], c: &LearnerCfg) -> Option<AcqResult> {
    if t.len() < 2 {
        return None;
    }
    let d_min = t
        .windows(2)
        .map(|w| w[1] - w[0])
        .fold(f64::INFINITY, f64::min);
    if !(d_min > 0.0 && d_min.is_finite()) {
        return None;
    }
    let kmax = (d_min / c.period_min_s).floor() as i64;
    (1..=kmax).find_map(|k| try_period(t, d_min / k as f64, c))
}

/// Fast relock with a known period: `Some` when the last two arrivals are
/// 1..=FAST_RELOCK_MAX_SLOTS periods apart within FAST_RELOCK_TOL_S.
pub fn fast_relock(t: &[f64], p_old: f64) -> Option<AcqResult> {
    if t.len() < 2 || p_old.is_nan() || p_old <= 0.0 {
        return None;
    }
    let (prev, last) = (t[t.len() - 2], t[t.len() - 1]);
    let d = last - prev;
    let k = (d / p_old).round() as i64;
    let err = (d - k as f64 * p_old).abs();
    if k < 1 || k > i64::from(FAST_RELOCK_MAX_SLOTS) || err.is_nan() || err > FAST_RELOCK_TOL_S {
        return None;
    }
    Some(AcqResult {
        period: p_old,
        phi: last,
        sigma: err,
        span: k,
        n: 2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcfg() -> LearnerCfg {
        LearnerCfg::default()
    }

    #[test]
    fn measured_arrivals() {
        // Today's log: decodes at 0, 90, 150, 180, 210, 270 s.
        let t = [0.0, 90.0, 150.0, 180.0, 210.0, 270.0];
        let a = fit(&t, &lcfg()).expect("fit");
        assert!((a.period - 30.0).abs() <= 0.05);
        assert_eq!(a.span, 9);
        assert!((a.phi - 270.0).abs() <= 0.05);
        assert_eq!(a.n, 6);
    }

    #[test]
    fn acquire_rejects() {
        let c = lcfg();
        assert!(fit(&[5.0], &c).is_none());
        assert!(fit(&[5.0, 5.0, 5.0], &c).is_none());
        // No lattice: random-ish times.
        assert!(fit(&[0.0, 13.1, 29.7, 52.2, 61.0, 80.9], &c).is_none());
        // Period outside the bounds.
        let c20 = LearnerCfg {
            period_max_s: 20.0,
            ..lcfg()
        };
        let p30 = [0.0, 30.0, 60.0, 90.0, 120.0];
        assert!(fit(&p30, &c20).map_or(true, |a| a.period <= 20.0));
        // Too close for the minimum period.
        assert!(fit(&[0.0, 2.0, 4.0, 6.0, 8.0], &c).is_none());
        // Non-finite input never locks.
        assert!(fit(&[0.0, f64::NAN, 60.0], &c).is_none());
        assert!(fit(&[0.0, f64::INFINITY], &c).is_none());
    }

    #[test]
    fn fast_relock_cases() {
        let ok = [100.0, 160.1];
        let a = fast_relock(&ok, 30.0).expect("relock");
        assert_eq!(a.span, 2);
        assert_eq!(a.period, 30.0);
        assert_eq!(a.phi, 160.1);
        assert_eq!(a.n, 2);
        assert!(fast_relock(&[100.0, 131.0], 30.0).is_none());
        assert!(fast_relock(&[100.0, 250.0], 30.0).is_none());
        assert!(fast_relock(&ok, 0.0).is_none());
        assert!(fast_relock(&ok[..1], 30.0).is_none());
        assert!(fast_relock(&[100.0, f64::NAN], 30.0).is_none());
    }
}
