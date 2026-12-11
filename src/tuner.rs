// SPDX-License-Identifier: GPL-3.0-or-later
//! Hop thread: performs the blocking retunes the scheduler asks for, so the
//! control loop never waits on USB control transfers.
//!
//! Hop sequence: route BLANK now; retune; route the target band from the
//! buffer counter + `settle_buffers`. A failed retune returns to 1090.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use tracing::{error, warn};

use crate::band::Band;
use crate::defaults::{SAMPLE_RATE, T_SWITCH_EMA_ALPHA, T_SWITCH_S, USB_BUF_BYTES};
use crate::radio::Radio;
use crate::router::{Route, RouterCtl};
use crate::time::mono_now;

/// Snapshot of the tuner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TunerStatus {
    pub cur: Band,
    pub want: Band,
    pub busy: bool,
    /// EMA of retune call + settle, seconds.
    pub t_switch: f64,
    pub last_call_s: f64,
    pub retunes: u64,
    pub retune_errors: u64,
}

struct State {
    st: TunerStatus,
    stop: bool,
}

pub struct Tuner {
    shared: Arc<(Mutex<State>, Condvar)>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

fn route_of(b: Band) -> Route {
    match b {
        Band::B433 => Route::R433,
        Band::B1090 => Route::R1090,
    }
}

fn buffer_s() -> f64 {
    USB_BUF_BYTES as f64 / 2.0 / f64::from(SAMPLE_RATE)
}

impl Tuner {
    /// The radio must already be tuned to `initial`.
    pub fn start(
        radio: Arc<dyn Radio>,
        ctl: Arc<RouterCtl>,
        settle_buffers: u32,
        initial: Band,
    ) -> std::io::Result<Tuner> {
        let st = TunerStatus {
            cur: initial,
            want: initial,
            busy: false,
            t_switch: T_SWITCH_S,
            last_call_s: 0.0,
            retunes: 0,
            retune_errors: 0,
        };
        ctl.route_from(0, route_of(initial));
        let shared = Arc::new((Mutex::new(State { st, stop: false }), Condvar::new()));
        let sh = shared.clone();
        let h = std::thread::Builder::new()
            .name("tuner".into())
            .spawn(move || run(&sh, radio.as_ref(), &ctl, settle_buffers))?;
        Ok(Tuner {
            shared,
            thread: Mutex::new(Some(h)),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn request(&self, b: Band) {
        let mut g = self.lock();
        if g.st.want != b {
            g.st.want = b;
            self.shared.1.notify_one();
        }
    }

    pub fn status(&self) -> TunerStatus {
        self.lock().st
    }

    /// Stops and joins the thread (waits for a hop in progress). Idempotent.
    pub fn stop(&self) {
        self.lock().stop = true;
        self.shared.1.notify_one();
        if let Some(h) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if h.join().is_err() {
                error!("tuner thread panicked");
            }
        }
    }
}

impl Drop for Tuner {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(sh: &(Mutex<State>, Condvar), radio: &dyn Radio, ctl: &RouterCtl, settle: u32) {
    let (mu, cv) = sh;
    let mut g = mu.lock().unwrap_or_else(|e| e.into_inner());
    while !g.stop {
        if g.st.want == g.st.cur {
            g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
            continue;
        }
        let to = g.st.want;
        g.st.busy = true;
        drop(g);
        let (ended, dt, ok) = hop(radio, ctl, settle, to);
        g = mu.lock().unwrap_or_else(|e| e.into_inner());
        record(&mut g.st, ended, dt, ok, settle);
        if ended != to {
            g.st.want = ended; // the scheduler asks again on its next tick
        }
    }
}

fn record(st: &mut TunerStatus, ended: Band, dt: f64, ok: bool, settle: u32) {
    st.cur = ended;
    st.busy = false;
    st.retunes += 1;
    st.last_call_s = dt;
    if ok {
        let sample = dt + f64::from(settle) * buffer_s();
        st.t_switch = (1.0 - T_SWITCH_EMA_ALPHA) * st.t_switch + T_SWITCH_EMA_ALPHA * sample;
    } else {
        st.retune_errors += 1;
    }
}

/// Returns the band the radio ended on, the call duration and success.
fn hop(radio: &dyn Radio, ctl: &RouterCtl, settle: u32, to: Band) -> (Band, f64, bool) {
    ctl.route_from(0, Route::Blank);
    let t0 = mono_now();
    let res = radio.tune(to);
    let dt = mono_now() - t0;
    let ended = match &res {
        Ok(()) => to,
        Err(e) => {
            warn!(
                "retune to {} failed after {:.0} ms ({e:#}), returning to 1090",
                to.name(),
                dt * 1e3
            );
            if let Err(e2) = radio.tune(Band::B1090) {
                error!("retune back to 1090 failed too: {e2:#}");
            }
            Band::B1090
        }
    };
    ctl.route_from(ctl.seq() + u64::from(settle), route_of(ended));
    (ended, dt, res.is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::BufferSink;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Fake {
        calls: AtomicU32,
        fail_433: bool,
    }
    impl Radio for Fake {
        fn name(&self) -> String {
            "fake".into()
        }
        fn tune(&self, b: Band) -> anyhow::Result<()> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(5));
            if self.fail_433 && b == Band::B433 {
                anyhow::bail!("nope");
            }
            Ok(())
        }
        fn start(&self, _s: BufferSink) -> anyhow::Result<()> {
            Ok(())
        }
        fn stop(&self) {}
        fn stream_ended(&self) -> bool {
            false
        }
    }

    fn wait_idle(t: &Tuner, want: Band) -> TunerStatus {
        for _ in 0..400 {
            let s = t.status();
            if !s.busy && s.cur == want && s.want == want {
                return s;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        t.status()
    }

    #[test]
    fn hops_and_routes_after_settle() {
        let ctl = Arc::new(RouterCtl::new());
        let r = Arc::new(Fake {
            calls: AtomicU32::new(0),
            fail_433: false,
        });
        let t = Tuner::start(r.clone(), ctl.clone(), 2, Band::B1090).unwrap();
        assert_eq!(ctl.route_for(0), Route::R1090);
        t.request(Band::B433);
        let s = wait_idle(&t, Band::B433);
        assert_eq!((s.cur, s.retunes, s.retune_errors), (Band::B433, 1, 0));
        assert_eq!(ctl.route_for(1), Route::Blank);
        assert_eq!(ctl.route_for(2), Route::R433);
        assert!(s.t_switch < T_SWITCH_S && s.last_call_s >= 0.005);
        t.stop();
        t.stop();
    }

    #[test]
    fn failed_retune_returns_to_1090() {
        let ctl = Arc::new(RouterCtl::new());
        let r = Arc::new(Fake {
            calls: AtomicU32::new(0),
            fail_433: true,
        });
        let t = Tuner::start(r.clone(), ctl.clone(), 2, Band::B1090).unwrap();
        t.request(Band::B433);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let s = t.status();
        assert_eq!(
            (s.cur, s.want, s.retune_errors),
            (Band::B1090, Band::B1090, 1)
        );
        assert_eq!(r.calls.load(Ordering::Relaxed), 2);
        assert_eq!(ctl.route_for(5), Route::R1090);
    }
}
