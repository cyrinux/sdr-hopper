// SPDX-License-Identifier: GPL-3.0-or-later
//! Clocks. All scheduling uses monotonic seconds as `f64` since process start.

use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Monotonic seconds since the first call in this process.
pub fn mono_now() -> f64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Unix time in seconds.
pub fn wall_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Sleeps for `s` seconds (no-op for non-positive or non-finite values).
pub fn sleep_s(s: f64) {
    if s.is_finite() && s > 0.0 {
        std::thread::sleep(std::time::Duration::from_secs_f64(s));
    }
}
