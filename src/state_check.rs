// SPDX-License-Identifier: GPL-3.0-or-later
//! Validation of saved devices: a state file is untrusted input, so every
//! number is checked before it reaches a tracker.

use super::SavedDev;
use crate::config::LearnerCfg;
use crate::defaults::{DEADLINE_EXTRA_S, MAX_STR, WINDOW_CLOSE_EXTRA_S};

/// Same bounds as the track entries of the configuration.
const ID_MAX: i64 = 1_000_000_000_000_000;
const CHANNEL_MAX: i64 = 255;
/// Relative slack on `C01^2 <= C00 * C11` for rounding in the filter.
const COV_PSD_REL_TOL: f64 = 1e-6;

/// Why a saved device is not restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Reject {
    #[error("malformed entry")]
    Malformed,
    #[error("model is empty, too long or has control characters")]
    Model,
    #[error("id out of range")]
    Id,
    #[error("channel out of range")]
    Channel,
    #[error("non-finite number")]
    NonFinite,
    #[error("negative variance")]
    NegativeVariance,
    #[error("covariance is not symmetric positive semi-definite")]
    NotPsd,
    #[error("period outside the configured bounds")]
    Period,
    #[error("phase is more than one period away from the save time")]
    Phase,
    #[error("saved in the future")]
    Age,
}

fn integral(v: f64, lo: i64, hi: i64) -> Option<i64> {
    let ok = v.is_finite() && v.fract() == 0.0 && v >= lo as f64 && v <= hi as f64;
    ok.then_some(v as i64)
}

/// On-disk id (a JSON number, `any` for "any id") to the config's form.
pub(super) fn id_from_wire(v: f64, any: i64) -> Result<Option<i64>, Reject> {
    let i = integral(v, any, ID_MAX).ok_or(Reject::Id)?;
    Ok((i != any).then_some(i))
}

pub(super) fn channel_from_wire(v: f64) -> Result<i64, Reject> {
    integral(v, 0, CHANNEL_MAX).ok_or(Reject::Channel)
}

fn model(m: &str) -> Result<(), Reject> {
    let ok = !m.is_empty() && m.len() <= MAX_STR && !m.chars().any(char::is_control);
    ok.then_some(()).ok_or(Reject::Model)
}

fn covariance(c: &[[f64; 2]; 2]) -> Result<(), Reject> {
    let [[c00, c01], [c10, c11]] = *c;
    if c00 < 0.0 || c11 < 0.0 {
        return Err(Reject::NegativeVariance);
    }
    // Bounds keep c00 * c11 finite and the first update after a restore
    // sane: 100 s of phase sigma, 1 s of period sigma.
    if c00 > 1e4 || c11 > 1.0 {
        return Err(Reject::NotPsd);
    }
    if c01 != c10 || c01 * c01 > c00 * c11 * (1.0 + COV_PSD_REL_TOL) {
        return Err(Reject::NotPsd);
    }
    Ok(())
}

/// Checks that need no configuration.
pub(super) fn device(d: &SavedDev) -> Result<(), Reject> {
    model(&d.model)?;
    if d.id.is_some_and(|i| !(0..=ID_MAX).contains(&i)) {
        return Err(Reject::Id);
    }
    if d.channel.is_some_and(|c| !(0..=CHANNEL_MAX).contains(&c)) {
        return Err(Reject::Channel);
    }
    let finite = [d.period, d.phi_unix, d.sm, d.hit_rate]
        .iter()
        .chain(d.cov.iter().flatten())
        .all(|v| v.is_finite());
    if !finite {
        return Err(Reject::NonFinite);
    }
    covariance(&d.cov)
}

/// Everything, against the learner configuration, the save time and the
/// state's age (now minus save time).
pub(super) fn apply(
    d: &SavedDev,
    lc: &LearnerCfg,
    saved_unix: f64,
    age: f64,
) -> Result<(), Reject> {
    device(d)?;
    if !saved_unix.is_finite() || !age.is_finite() {
        return Err(Reject::NonFinite);
    }
    if age < 0.0 {
        return Err(Reject::Age);
    }
    if !(d.period >= lc.period_min_s && d.period <= lc.period_max_s) {
        return Err(Reject::Period);
    }
    // A tracker's phase is the next arrival, at most a period (plus the
    // window past its deadline) away from the time it was saved.
    let slack = d.period + lc.margin_max_s + WINDOW_CLOSE_EXTRA_S + DEADLINE_EXTRA_S;
    if d.tracking && (d.phi_unix - saved_unix).abs() > slack {
        return Err(Reject::Phase);
    }
    Ok(())
}
