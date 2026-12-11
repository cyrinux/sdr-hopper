// SPDX-License-Identifier: GPL-3.0-or-later
//! Control loop: a 10 ms tick that feeds decode times to the scheduler,
//! drives the tuner, supervises the children and the radio, and publishes
//! status. Nothing here blocks on I/O: rtl_433 lines arrive through a
//! channel (timestamped by their reader thread), HTTP and MQTT have their
//! own threads, and state files are written by a short-lived thread.

use std::io::Read;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use nix::fcntl::{fcntl, FcntlArg};
use tracing::{debug, error, info, warn};

use super::{App, Line, EXIT_CHILD_FAILED, EXIT_OK, EXIT_RADIO_LOST};
use crate::child::{stop_all, Managed};
use crate::config::RunMode;
use crate::defaults::{
    CHILD_STOP_GRACE_S, READSB_PIPE_BYTES, STATE_SAVE_EVERY_S, STATUS_EVERY_S, STREAM_STALL_S,
};
use crate::events::{parse_event, same_sensor_kind, LineBuf, RtlEvent};
use crate::idtrack::Verdict;
use crate::state::SavedState;
use crate::time::{mono_now, sleep_s, wall_now};

const TICK_S: f64 = 0.010;
const PUBLISH_EVERY_S: f64 = 1.0;
/// readsb not reading its stdin for this long counts as hung.
const SINK_STALL_S: f64 = 10.0;
const RTL433_UNATTACHED_S: f64 = 15.0;
/// Whole shutdown budget; the exit watchdog fires after it (SIGTERM to gone < 4 s).
const SHUTDOWN_DEADLINE: Duration = Duration::from_millis(3500);
const EXIT_GRACE: Duration = Duration::from_millis(300);

fn read_lines(mut out: std::process::ChildStdout, tx: Sender<Line>) {
    let mut lb = LineBuf::new();
    let mut buf = [0u8; 8192];
    loop {
        match out.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let t = mono_now();
                let mut gone = false;
                lb.feed(&buf[..n], |l| {
                    gone |= tx
                        .send(Line {
                            text: l.to_string(),
                            t,
                        })
                        .is_err()
                });
                if gone {
                    break;
                }
            }
        }
    }
}

impl App {
    /// Runs until SIGTERM/SIGINT or a fatal condition; returns the exit code
    /// after shutting everything down.
    pub fn run(mut self) -> i32 {
        let code = loop {
            if self.term.load(Ordering::Acquire) {
                info!("signal: stopping");
                break EXIT_OK;
            }
            let now = mono_now();
            if let Some(code) = self.step(now) {
                break code;
            }
            sleep_s(TICK_S - (mono_now() - now));
        };
        self.shutdown(code);
        code
    }

    fn step(&mut self, now: f64) -> Option<i32> {
        self.drain_lines();
        self.apply_override(now);
        let ts = self.tuner.status();
        self.sched = self.sched.clone().set_t_switch(ts.t_switch).tick(now);
        self.tuner.request(self.sched.want(now).band);
        if self.sched.mode != self.last_mode {
            info!(
                "mode {} -> {}",
                self.last_mode.name(),
                self.sched.mode.name()
            );
            self.last_mode = self.sched.mode;
            self.next_status = now;
        }
        if let Some(code) = self.supervise(now) {
            return Some(code);
        }
        if let Some(code) = self.check_radio(now) {
            return Some(code);
        }
        self.periodic(now);
        None
    }

    fn drain_lines(&mut self) {
        let Some(rx) = &self.lines else { return };
        let lines: Vec<Line> = rx.try_iter().collect();
        lines.into_iter().for_each(|l| self.on_line(&l));
    }

    fn on_line(&mut self, l: &Line) {
        self.n_lines += 1;
        let Some(ev) = parse_event(&l.text) else {
            return;
        };
        let Some(dev) = self.match_event(&ev, l.t) else {
            self.other_events += 1;
            return;
        };
        self.decodes[dev] += 1;
        self.last_decode[dev] = Some(l.t);
        debug!(
            "decode {} at {:+.3} s from prediction",
            ev.model,
            l.t - self.sched.dev[dev].trk.phi
        );
        self.sched = self.sched.clone().on_event(dev, l.t);
    }

    /// The track entry an event belongs to: same model (and channel, when
    /// configured) and the id that entry follows, possibly adopting a new
    /// id after a battery change (see [`crate::idtrack`]).
    fn followed_ids(&self) -> Vec<Option<i64>> {
        self.ids.iter().map(|t| t.followed()).collect()
    }

    fn match_event(&mut self, ev: &RtlEvent, t: f64) -> Option<usize> {
        (0..self.cfg.track.len()).find(|&i| {
            if !same_sensor_kind(ev, &self.cfg.track[i]) {
                return false;
            }
            let silent = t - self.last_decode[i].unwrap_or(self.started);
            let trk = &self.sched.dev[i].trk;
            let period = if trk.is_tracking() {
                trk.period
            } else {
                trk.p_old
            };
            match self.ids[i].on_event(ev.id, silent, period) {
                Verdict::Match => true,
                Verdict::Adopted { from: None, to } => {
                    info!("{}: following id {to}", ev.model);
                    true
                }
                Verdict::Adopted {
                    from: Some(from),
                    to,
                } => {
                    warn!(
                        "{}: id {from} silent for {silent:.0} s, now following id {to} \
                         (battery change?); the learned period is kept",
                        ev.model
                    );
                    true
                }
                Verdict::Foreign => false,
            }
        })
    }

    fn apply_override(&mut self, now: f64) {
        let Some(m) = self.mqtt.as_ref().and_then(|q| q.take_override()) else {
            return;
        };
        if m == self.sched.override_mode {
            return;
        }
        info!("mode override: {}", m.name());
        self.sched = self.sched.clone().set_override(m, now);
        self.ctl.set_hopping(m == RunMode::Auto);
    }

    fn supervise(&mut self, now: f64) -> Option<i32> {
        if let Some(r) = self.readsb.as_mut() {
            if let Some(e) = r.poll_exit(now) {
                if let Some(s) = &self.sink_1090 {
                    s.detach();
                }
                if e.give_up {
                    error!("readsb failed too many times in a row, giving up");
                    return Some(EXIT_CHILD_FAILED);
                }
            }
        }
        if let Some(e) = self.rtl433.poll_exit(now) {
            self.lines = None;
            if e.give_up {
                error!("rtl_433 failed too many times in a row, giving up");
                return Some(EXIT_CHILD_FAILED);
            }
        }
        self.watch_readsb_stall(now);
        self.watch_rtl433_detached(now);
        self.spawn_due(now);
        None
    }

    /// rtl_433 normally exits when its rtl_tcp connection drops (write
    /// timeout, refused peer). If it lingers unconnected, restart it so the
    /// server is armed again for the new process.
    fn watch_rtl433_detached(&mut self, now: f64) {
        if self.rtl433.pid().is_none() || self.sink_433.attached() {
            self.r433_unattached_since = None;
            return;
        }
        let since = *self.r433_unattached_since.get_or_insert(now);
        if now - since > RTL433_UNATTACHED_S {
            warn!("rtl_433 has had no rtl_tcp connection for {RTL433_UNATTACHED_S:.0} s, restarting it");
            self.rtl433.kill_now();
            self.r433_unattached_since = None;
        }
    }

    fn watch_readsb_stall(&mut self, now: f64) {
        let stalled = self.sink_1090.as_ref().map_or(0.0, |s| s.stalled_for(now));
        if stalled > SINK_STALL_S {
            if let Some(r) = self.readsb.as_mut().filter(|r| r.pid().is_some()) {
                warn!("readsb has not read its input for {stalled:.0} s, killing it");
                r.kill_now();
            }
        }
    }

    fn spawn_due(&mut self, now: f64) {
        if let (Some(r), Some(sink)) = (self.readsb.as_mut(), self.sink_1090.as_ref()) {
            if r.due(now) {
                if let Ok(sp) = r.spawn(now) {
                    if let Some(stdin) = sp.stdin {
                        if let Err(e) =
                            fcntl(stdin.as_fd(), FcntlArg::F_SETPIPE_SZ(READSB_PIPE_BYTES))
                        {
                            debug!("cannot enlarge the readsb pipe: {e}");
                        }
                        sink.attach(Box::new(stdin));
                        self.ctl.request_clock_reset(now);
                    }
                }
            }
        }
        if self.rtl433.due(now) {
            if let Ok(sp) = self.rtl433.spawn(now) {
                if let Some(pid) = self.rtl433.pid() {
                    self.rtltcp.expect(pid);
                }
                self.lines = sp.stdout.map(|out| {
                    let (tx, rx) = mpsc::channel();
                    let spawned = std::thread::Builder::new()
                        .name("rtl_433-out".into())
                        .spawn(move || read_lines(out, tx));
                    if let Err(e) = spawned {
                        error!("cannot start the rtl_433 reader thread: {e}");
                    }
                    rx
                });
            }
        }
    }

    /// The radio is lost when its stream ended or no buffer arrived for
    /// `STREAM_STALL_S`: exit non-zero so the supervisor restarts us.
    fn check_radio(&mut self, now: f64) -> Option<i32> {
        let seq = self.ctl.seq();
        if seq != self.last_seq.0 {
            self.last_seq = (seq, now);
        }
        if self.radio.stream_ended() {
            error!("radio stream ended: exiting");
            return Some(EXIT_RADIO_LOST);
        }
        if now - self.last_seq.1 > STREAM_STALL_S {
            error!("no samples from the radio for {STREAM_STALL_S} s: exiting");
            return Some(EXIT_RADIO_LOST);
        }
        None
    }

    fn periodic(&mut self, now: f64) {
        if now >= self.next_publish {
            self.publish_http(now);
            self.next_publish = now + PUBLISH_EVERY_S;
        }
        if now >= self.next_status {
            self.duty_sample(now);
            if let Some(m) = &self.mqtt {
                m.publish_status(&self.snapshot(now).to_json());
            }
            self.next_status = now + STATUS_EVERY_S;
        }
        if self.hup.swap(false, Ordering::AcqRel) || now >= self.next_save {
            self.save_state_async(now);
            self.next_save = now + STATE_SAVE_EVERY_S;
        }
    }

    fn save_state_async(&mut self, now: f64) {
        if self.cfg.state_file.is_empty() {
            return;
        }
        if self.saver.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let st = SavedState::capture(&self.sched, &self.cfg, now, wall_now())
            .with_matched(&self.cfg, &self.followed_ids());
        let path = PathBuf::from(&self.cfg.state_file);
        self.saver = std::thread::Builder::new()
            .name("state-save".into())
            .spawn(move || save(&st, &path))
            .ok();
    }

    /// Stops everything within `SHUTDOWN_DEADLINE`: decoders first (in
    /// parallel with the MQTT goodbye), then the state, then the radio side
    /// with bounded waits. A watchdog exits the process with `code` if any
    /// step still hangs (a wedged USB device, a stuck socket).
    fn shutdown(mut self, code: i32) {
        let t0 = Instant::now();
        let deadline = t0 + SHUTDOWN_DEADLINE;
        spawn_exit_watchdog(code, SHUTDOWN_DEADLINE + EXIT_GRACE);
        let mqtt = self.mqtt.take().map(|m| {
            std::thread::Builder::new()
                .name("mqtt-stop".into())
                .spawn(move || m.stop())
        });
        // Close the decoders' inputs first: blocked on a silent pipe or
        // socket, they would not act on SIGTERM until the grace expires.
        self.rtltcp.close();
        if let Some(s) = &self.sink_1090 {
            s.detach();
        }
        self.sink_433.detach();
        let mut kids: Vec<&mut Managed> = self.readsb.iter_mut().collect();
        kids.push(&mut self.rtl433);
        let took = stop_all(&mut kids, Duration::from_secs_f64(CHILD_STOP_GRACE_S));
        info!("children stopped in {:.2} s", took.as_secs_f64());
        if let Some(h) = self.saver.take() {
            join_by(h, deadline, "state saver");
        }
        if !self.cfg.state_file.is_empty() {
            let st = SavedState::capture(&self.sched, &self.cfg, mono_now(), wall_now())
                .with_matched(&self.cfg, &self.followed_ids());
            save(&st, &PathBuf::from(&self.cfg.state_file));
        }
        let (tuner, radio) = (self.tuner.clone(), self.radio.clone());
        let radio_side = std::thread::Builder::new()
            .name("radio-stop".into())
            .spawn(move || {
                tuner.stop();
                radio.stop();
            });
        if let Ok(h) = radio_side {
            // Leave time for the cheap steps below even if the radio hangs.
            join_by(h, deadline - Duration::from_millis(300), "radio");
        }
        if let Some(s) = &self.sink_1090 {
            s.stop_by(deadline);
        }
        self.sink_433.stop_by(deadline);
        if let Some(Ok(h)) = mqtt {
            join_by(h, deadline, "mqtt");
        }
        if let Some(h) = self.http.take() {
            h.stop();
        }
        info!("stopped in {:.2} s", t0.elapsed().as_secs_f64());
    }
}

/// Waits for `h` until `deadline`, then leaves it behind.
fn join_by(h: std::thread::JoinHandle<()>, deadline: Instant, what: &str) {
    while !h.is_finished() {
        if Instant::now() >= deadline {
            warn!("{what} did not stop in time; leaving it behind");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = h.join();
}

/// Backstop: whatever hangs, the process exits with `code` after `after`.
fn spawn_exit_watchdog(code: i32, after: Duration) {
    let _ = std::thread::Builder::new()
        .name("exit-watchdog".into())
        .spawn(move || {
            std::thread::sleep(after);
            error!(
                "shutdown exceeded {:.1} s; exiting now",
                after.as_secs_f64()
            );
            std::process::exit(code);
        });
}

fn save(st: &SavedState, path: &std::path::Path) {
    match st.save(path) {
        Ok(()) => debug!("state saved ({} devices)", st.devices.len()),
        Err(e) => warn!("cannot save state to {}: {e}", path.display()),
    }
}
