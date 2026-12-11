// SPDX-License-Identifier: GPL-3.0-or-later
//! Status snapshot, duty cycle and health of the running daemon.

use std::sync::atomic::Ordering;

use super::App;
use crate::defaults::{DUTY_WINDOW_S, STATUS_EVERY_S, STREAM_STALL_S};
use crate::router::RouterStats;
use crate::status::{ChildStatus, Children, DevStatus, Duty, LineStats, RadioStatus, Status};

/// Fractions of buffers routed to 1090 and 433 between two counter samples.
pub fn duty_between(old: &RouterStats, new: &RouterStats) -> Duty {
    let total = new.buffers.saturating_sub(old.buffers) as f64;
    if total <= 0.0 {
        return Duty::default();
    }
    Duty {
        adsb_5m: new.buf_1090.saturating_sub(old.buf_1090) as f64 / total,
        rtl433_5m: new.buf_433.saturating_sub(old.buf_433) as f64 / total,
    }
}

impl App {
    pub(super) fn duty_sample(&mut self, now: f64) {
        let keep = (DUTY_WINDOW_S / STATUS_EVERY_S) as usize + 1;
        self.duty.push_back((now, self.ctl.stats()));
        while self.duty.len() > keep {
            self.duty.pop_front();
        }
    }

    fn duty(&self) -> Duty {
        match (self.duty.front(), self.duty.back()) {
            (Some(o), Some(n)) if self.duty.len() >= 2 => duty_between(&o.1, &n.1),
            _ => Duty::default(),
        }
    }

    fn device(&self, i: usize, now: f64) -> DevStatus {
        let d = &self.sched.dev[i];
        let (t, p) = (&d.trk, &d.tp);
        let tr = &self.cfg.track[i];
        let tracking = t.is_tracking();
        let next = tracking.then(|| {
            let w = t.window(p, 0, f64::INFINITY);
            let w = if w.open < now {
                t.window(p, 1, f64::INFINITY)
            } else {
                w
            };
            w.open - now
        });
        DevStatus {
            model: tr.model.clone(),
            id: tr.id,
            matched_id: self.ids[i].followed(),
            state: t.st.name(),
            period_s: if tracking { t.period } else { t.p_old },
            phase_sigma_ms: if tracking {
                t.cov[0][0].max(0.0).sqrt() * 1e3
            } else {
                0.0
            },
            margin_ms: if tracking { t.margin(p) * 1e3 } else { 0.0 },
            next_window_in_s: next,
            hits: t.hits,
            misses: t.misses,
            consecutive_misses: t.consec_miss,
            hit_rate: t.hit_rate,
            decodes: self.decodes[i],
            last_decode_age_s: self.last_decode[i].map(|z| now - z),
        }
    }

    pub(super) fn snapshot(&self, now: f64) -> Status {
        let ts = self.tuner.status();
        let rs = self.ctl.stats();
        Status {
            mode: self.sched.mode.name(),
            override_mode: self.sched.override_mode.name(),
            uptime_s: (now - self.started).max(0.0) as u64,
            duty: self.duty(),
            radio: RadioStatus {
                band: ts.cur.name(),
                t_switch_ms: ts.t_switch * 1e3,
                last_call_ms: ts.last_call_s * 1e3,
                retunes: ts.retunes,
                retune_errors: ts.retune_errors,
                clock_slips: rs.clock_slips,
                dropped_1090: rs.dropped_1090,
                dropped_433: rs.dropped_433,
                buffers: rs.buffers,
                buffers_1090: rs.buf_1090,
                buffers_433: rs.buf_433,
            },
            devices: (0..self.cfg.track.len())
                .map(|i| self.device(i, now))
                .collect(),
            children: Children {
                readsb: self.readsb.as_ref().map(|r| ChildStatus {
                    pid: r.pid().unwrap_or(0),
                    restarts: r.restarts(),
                }),
                rtl_433: ChildStatus {
                    pid: self.rtl433.pid().unwrap_or(0),
                    restarts: self.rtl433.restarts(),
                },
            },
            rtl_433: LineStats {
                lines: self.n_lines,
                other_events: self.other_events,
                rtl_tcp_rejected: self.rtltcp.rejected(),
            },
        }
    }

    /// Samples are flowing and every enabled decoder is running.
    fn healthy(&self, now: f64) -> bool {
        let streaming = now - self.last_seq.1 < STREAM_STALL_S && !self.radio.stream_ended();
        let kids =
            self.rtl433.pid().is_some() && self.readsb.as_ref().is_none_or(|r| r.pid().is_some());
        streaming && kids
    }

    pub(super) fn publish_http(&self, now: f64) {
        let json = self.snapshot(now).to_json();
        *self
            .published
            .status_json
            .write()
            .unwrap_or_else(|e| e.into_inner()) = json;
        self.published
            .healthy
            .store(self.healthy(now), Ordering::Release);
        self.published.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duty_fractions() {
        let o = RouterStats {
            buffers: 100,
            buf_1090: 90,
            buf_433: 5,
            ..RouterStats::default()
        };
        let n = RouterStats {
            buffers: 200,
            buf_1090: 185,
            buf_433: 10,
            ..RouterStats::default()
        };
        let d = duty_between(&o, &n);
        assert!((d.adsb_5m - 0.95).abs() < 1e-12 && (d.rtl433_5m - 0.05).abs() < 1e-12);
        assert_eq!(duty_between(&n, &n), Duty::default());
    }
}
