// SPDX-License-Identifier: GPL-3.0-or-later
//! Which rtl_433 `id` a track entry currently follows.
//!
//! Some sensors (the Emax-W6 among them) pick a new random id when their
//! batteries are changed. A track entry is therefore keyed by model and
//! channel; the id is only what it currently follows:
//!
//! - it starts with the configured `id`, or, without one, locks onto the
//!   first id heard, so a neighbour's sensor of the same model cannot mix
//!   its bursts into the learner;
//! - a different id on the same model/channel is ignored while the followed
//!   one is alive. Once the followed id has been silent for
//!   [`adopt_after_s`] and the same new id has been heard
//!   [`ADOPT_CONFIRMATIONS`] times in a row, that id is adopted. The learned
//!   period is kept (the learner re-acquires the new phase by itself).

/// Consecutive decodes of the same new id needed before adopting it.
pub const ADOPT_CONFIRMATIONS: u32 = 2;
/// Silence of the followed id, in periods, before another id may be adopted.
pub const ADOPT_SILENT_PERIODS: f64 = 4.0;
/// Lower bound on that silence, in seconds.
pub const ADOPT_SILENT_MIN_S: f64 = 120.0;
/// Silence required when the period is unknown.
pub const ADOPT_SILENT_UNKNOWN_S: f64 = 600.0;

/// Silence before another id may be adopted, for a sensor with `period_s`
/// (0 when unknown).
pub fn adopt_after_s(period_s: f64) -> f64 {
    if period_s > 0.0 {
        (ADOPT_SILENT_PERIODS * period_s).max(ADOPT_SILENT_MIN_S)
    } else {
        ADOPT_SILENT_UNKNOWN_S
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The event belongs to this track entry.
    Match,
    /// It does, and its id replaces `from` (`None`: first lock-on).
    Adopted { from: Option<i64>, to: i64 },
    /// Same model/channel, but another sensor: not ours (yet).
    Foreign,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdTracker {
    followed: Option<i64>,
    candidate: Option<(i64, u32)>,
}

impl IdTracker {
    /// `id`: the configured id, or a previously adopted one.
    pub fn new(id: Option<i64>) -> IdTracker {
        IdTracker {
            followed: id,
            candidate: None,
        }
    }

    /// The id currently followed (`None`: none heard yet, or the sensor
    /// sends no id).
    pub fn followed(&self) -> Option<i64> {
        self.followed
    }

    /// Classifies an event of this entry's model and channel carrying `id`.
    /// `silent_s` is how long the followed id has been silent (since its
    /// last decode or since start), `period_s` its period (0 when unknown).
    pub fn on_event(&mut self, id: Option<i64>, silent_s: f64, period_s: f64) -> Verdict {
        let (Some(followed), Some(id)) = (self.followed, id) else {
            return self.lock_on(id);
        };
        if id == followed {
            self.candidate = None;
            return Verdict::Match;
        }
        if silent_s < adopt_after_s(period_s) {
            self.candidate = None;
            return Verdict::Foreign;
        }
        let seen = match self.candidate {
            Some((c, n)) if c == id => n + 1,
            _ => 1,
        };
        if seen < ADOPT_CONFIRMATIONS {
            self.candidate = Some((id, seen));
            return Verdict::Foreign;
        }
        self.candidate = None;
        self.followed = Some(id);
        Verdict::Adopted {
            from: Some(followed),
            to: id,
        }
    }

    /// Nothing followed yet, or an event without id.
    fn lock_on(&mut self, id: Option<i64>) -> Verdict {
        match (self.followed, id) {
            (None, Some(id)) => {
                self.followed = Some(id);
                Verdict::Adopted { from: None, to: id }
            }
            // A sensor without ids, or an id-less line from a followed one.
            _ => Verdict::Match,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_id_matches_and_others_are_foreign_while_it_is_alive() {
        let mut t = IdTracker::new(Some(1428));
        assert_eq!(t.on_event(Some(1428), 0.0, 30.0), Verdict::Match);
        for _ in 0..5 {
            assert_eq!(t.on_event(Some(42), 10.0, 30.0), Verdict::Foreign);
        }
        assert_eq!(t.followed(), Some(1428));
    }

    #[test]
    fn battery_change_new_id_is_adopted_after_silence_and_confirmation() {
        // A station picks a new random id after a battery change.
        let mut t = IdTracker::new(Some(1428));
        let quiet = adopt_after_s(30.0);
        assert_eq!(quiet, 120.0);
        assert_eq!(t.on_event(Some(2051), quiet - 1.0, 30.0), Verdict::Foreign);
        assert_eq!(t.on_event(Some(2051), quiet, 30.0), Verdict::Foreign);
        assert_eq!(
            t.on_event(Some(2051), quiet + 30.0, 30.0),
            Verdict::Adopted {
                from: Some(1428),
                to: 2051
            }
        );
        assert_eq!(t.followed(), Some(2051));
        assert_eq!(t.on_event(Some(2051), 0.0, 30.0), Verdict::Match);
        assert_eq!(t.on_event(Some(1428), 5.0, 30.0), Verdict::Foreign);
    }

    #[test]
    fn alternating_strangers_are_never_adopted() {
        let mut t = IdTracker::new(Some(1));
        for i in 0..10 {
            let id = if i % 2 == 0 { 2 } else { 3 };
            assert_eq!(t.on_event(Some(id), 1e6, 30.0), Verdict::Foreign);
        }
        assert_eq!(t.followed(), Some(1));
    }

    #[test]
    fn a_followed_decode_resets_the_candidate() {
        let mut t = IdTracker::new(Some(1));
        assert_eq!(t.on_event(Some(2), 1e6, 30.0), Verdict::Foreign);
        assert_eq!(t.on_event(Some(1), 0.0, 30.0), Verdict::Match);
        assert_eq!(t.on_event(Some(2), 1e6, 30.0), Verdict::Foreign);
        assert_eq!(t.followed(), Some(1));
    }

    #[test]
    fn without_a_configured_id_the_first_id_heard_is_followed() {
        let mut t = IdTracker::new(None);
        assert_eq!(
            t.on_event(Some(9), 0.0, 0.0),
            Verdict::Adopted { from: None, to: 9 }
        );
        assert_eq!(t.on_event(Some(9), 0.0, 0.0), Verdict::Match);
        assert_eq!(t.on_event(Some(8), 0.0, 0.0), Verdict::Foreign);
    }

    #[test]
    fn sensors_without_ids_always_match() {
        let mut t = IdTracker::new(None);
        assert_eq!(t.on_event(None, 0.0, 0.0), Verdict::Match);
        assert_eq!(t.followed(), None);
        let mut t = IdTracker::new(Some(5));
        assert_eq!(t.on_event(None, 0.0, 30.0), Verdict::Match);
    }

    #[test]
    fn silence_threshold_scales_with_the_period() {
        assert_eq!(adopt_after_s(0.0), ADOPT_SILENT_UNKNOWN_S);
        assert_eq!(adopt_after_s(10.0), ADOPT_SILENT_MIN_S);
        assert_eq!(adopt_after_s(300.0), 1200.0);
    }
}
