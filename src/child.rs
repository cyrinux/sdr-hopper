// SPDX-License-Identifier: GPL-3.0-or-later
//! Child processes (readsb, rtl_433): spawn with pipes and a scrubbed
//! environment, forward stderr to the log, restart with exponential backoff,
//! stop with SIGTERM then SIGKILL.

use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;
use tracing::{info, warn};

use crate::defaults::{CHILD_BACKOFF_MAX_S, CHILD_MAX_FAILS, CHILD_STABLE_S};

/// Inherited variables a child must never see (ours are set explicitly).
const SCRUBBED_ENV: &[&str] = &[
    "SUPERVISOR_TOKEN",
    "HASSIO_TOKEN",
    "MQTT_USERNAME",
    "MQTT_PASSWORD",
];
const STDERR_LINE_MAX: usize = 1024;

#[derive(Clone, PartialEq)]
pub struct ChildSpec {
    pub name: &'static str,
    pub program: String,
    pub args: Vec<String>,
    /// Extra environment (credentials); never logged.
    pub env: Vec<(String, String)>,
    pub pipe_stdin: bool,
    pub pipe_stdout: bool,
}

impl std::fmt::Debug for ChildSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("ChildSpec")
            .field("name", &self.name)
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env_keys", &keys)
            .finish()
    }
}

/// Pipes of a freshly spawned child.
pub struct Spawned {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
}

/// Outcome of a child exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub status: ExitStatus,
    /// The child failed `CHILD_MAX_FAILS` times in a row: stop retrying.
    pub give_up: bool,
}

/// Backoff in seconds after `n` failures in a row (1, 2, 4 ... 30).
pub fn backoff(n: u32) -> f64 {
    let b = 2f64.powi(n.saturating_sub(1).min(16) as i32);
    b.min(CHILD_BACKOFF_MAX_S)
}

pub struct Managed {
    pub spec: ChildSpec,
    proc: Option<Child>,
    started_at: f64,
    next_start: f64,
    fails_in_row: u32,
    restarts: u32,
}

impl Managed {
    pub fn new(spec: ChildSpec) -> Managed {
        Managed {
            spec,
            proc: None,
            started_at: 0.0,
            next_start: 0.0,
            fails_in_row: 0,
            restarts: 0,
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.proc.as_ref().map(Child::id)
    }

    pub fn restarts(&self) -> u32 {
        self.restarts
    }

    /// Not running and its backoff has elapsed.
    pub fn due(&self, now: f64) -> bool {
        self.proc.is_none() && now >= self.next_start
    }

    /// Spawns now; on failure schedules a retry and returns the error.
    pub fn spawn(&mut self, now: f64) -> std::io::Result<Spawned> {
        match self.command().spawn() {
            Ok(mut ch) => {
                info!("{}: started pid {}", self.spec.name, ch.id());
                if let Some(err) = ch.stderr.take() {
                    forward_stderr(self.spec.name, err);
                }
                let sp = Spawned {
                    stdin: ch.stdin.take(),
                    stdout: ch.stdout.take(),
                };
                self.proc = Some(ch);
                self.started_at = now;
                Ok(sp)
            }
            Err(e) => {
                self.fails_in_row += 1;
                self.next_start = now + backoff(self.fails_in_row);
                warn!(
                    "{}: cannot start {}: {e}",
                    self.spec.name, self.spec.program
                );
                Err(e)
            }
        }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(&self.spec.program);
        c.args(&self.spec.args);
        for k in SCRUBBED_ENV {
            c.env_remove(k);
        }
        c.envs(self.spec.env.iter().map(|(k, v)| (k, v)));
        c.stdin(if self.spec.pipe_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        c.stdout(if self.spec.pipe_stdout {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        c.stderr(Stdio::piped());
        c
    }

    /// Reaps the child if it exited and schedules its restart.
    pub fn poll_exit(&mut self, now: f64) -> Option<Exit> {
        let status = match self.proc.as_mut()?.try_wait() {
            Ok(Some(s)) => s,
            Ok(None) => return None,
            Err(e) => {
                warn!("{}: wait failed: {e}", self.spec.name);
                return None;
            }
        };
        self.proc = None;
        let stable = now - self.started_at >= CHILD_STABLE_S;
        self.fails_in_row = if stable { 1 } else { self.fails_in_row + 1 };
        self.restarts += 1;
        self.next_start = now + backoff(self.fails_in_row);
        warn!(
            "{} exited ({status}); restart in {:.0} s",
            self.spec.name,
            self.next_start - now
        );
        Some(Exit {
            status,
            give_up: self.fails_in_row >= CHILD_MAX_FAILS,
        })
    }

    /// SIGKILL now (watchdog for a hung child); the exit is reaped by
    /// [`Managed::poll_exit`] as usual.
    pub fn kill_now(&mut self) {
        if let Some(pid) = self.pid() {
            let _ = kill(Pid::from_raw(pid as i32), Signal::SIGKILL);
        }
    }

    fn signal(&self, sig: Signal) {
        if let Some(pid) = self.pid() {
            let _ = kill(Pid::from_raw(pid as i32), sig);
        }
    }
}

/// Stops every running child in parallel: SIGTERM, wait up to `grace`, then
/// SIGKILL and reap. Returns how long it took.
pub fn stop_all(children: &mut [&mut Managed], grace: Duration) -> Duration {
    let t0 = Instant::now();
    children.iter().for_each(|c| c.signal(Signal::SIGTERM));
    while t0.elapsed() < grace && children.iter_mut().any(|c| still_running(c)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    for c in children.iter_mut() {
        if let Some(mut p) = c.proc.take() {
            warn!("{} ignored SIGTERM, killing it", c.spec.name);
            let _ = p.kill();
            let _ = p.wait();
        }
    }
    t0.elapsed()
}

fn still_running(c: &mut Managed) -> bool {
    match c.proc.as_mut().map(Child::try_wait) {
        Some(Ok(None)) => true,
        Some(_) => {
            c.proc = None;
            false
        }
        None => false,
    }
}

/// Printable form of a child's log line: control characters escaped and
/// length capped, so a child cannot forge log lines.
pub fn sanitize(line: &str) -> String {
    let mut s: String = line
        .chars()
        .take(STDERR_LINE_MAX)
        .flat_map(char::escape_default)
        .collect();
    if line.chars().count() > STDERR_LINE_MAX {
        s.push_str("...");
    }
    s
}

fn forward_stderr(name: &'static str, err: std::process::ChildStderr) {
    let r = std::thread::Builder::new()
        .name(format!("{name}-stderr"))
        .spawn(move || {
            for line in BufReader::new(err).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&line);
                let l = l.trim_end();
                if !l.is_empty() {
                    info!("[{name}] {}", sanitize(l));
                }
            }
        });
    if let Err(e) = r {
        warn!("{name}: cannot start the stderr thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn sh(name: &'static str, script: &str) -> Managed {
        Managed::new(ChildSpec {
            name,
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![("MQTT_PASSWORD".into(), "configured".into())],
            pipe_stdin: false,
            pipe_stdout: true,
        })
    }

    #[test]
    fn backoff_doubles_to_cap() {
        let v: Vec<f64> = (1..=7).map(backoff).collect();
        assert_eq!(v, [1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0]);
        assert_eq!(backoff(0), 1.0);
    }

    #[test]
    fn default_signal_state_and_scrubbed_env() {
        std::env::set_var("SUPERVISOR_TOKEN", "secret");
        let mut c = sh(
            "probe",
            "grep -E '^Sig(Blk|Ign)' /proc/self/status; echo T=${SUPERVISOR_TOKEN:-none} P=$MQTT_PASSWORD",
        );
        let mut sp = c.spawn(0.0).unwrap();
        let mut out = String::new();
        sp.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        let blk = out.lines().find(|l| l.starts_with("SigBlk")).unwrap();
        assert!(blk.ends_with("0000000000000000"), "{out}");
        let ign = out.lines().find(|l| l.starts_with("SigIgn")).unwrap();
        let mask = u64::from_str_radix(ign.split_whitespace().nth(1).unwrap(), 16).unwrap();
        assert_eq!(mask & (1 << 12), 0, "SIGPIPE must not be ignored: {out}");
        assert!(out.contains("T=none P=configured"), "{out}");
    }

    #[test]
    fn exit_schedules_restart_and_gives_up() {
        let mut c = sh("x", "exit 3");
        for i in 1..=CHILD_MAX_FAILS {
            assert!(c.due(1e9));
            c.spawn(0.0).unwrap();
            let e = loop {
                if let Some(e) = c.poll_exit(1.0) {
                    break e;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(e.status.code(), Some(3));
            assert_eq!(e.give_up, i == CHILD_MAX_FAILS);
        }
        assert_eq!(c.restarts(), CHILD_MAX_FAILS);
        assert!(!c.due(1.0));
    }

    #[test]
    fn spawn_failure_schedules_retry() {
        let mut c = Managed::new(ChildSpec {
            name: "missing",
            program: "/nonexistent/binary".into(),
            args: vec![],
            env: vec![],
            pipe_stdin: true,
            pipe_stdout: false,
        });
        assert!(c.spawn(10.0).is_err());
        assert!(!c.due(10.5));
        assert!(c.due(11.0));
    }

    #[test]
    fn stop_all_is_quick_even_when_sigterm_is_ignored() {
        let mut a = sh("polite", "sleep 100");
        let mut b = sh("stubborn", "trap '' TERM; while :; do sleep 0.05; done");
        a.spawn(0.0).unwrap();
        b.spawn(0.0).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let took = stop_all(&mut [&mut a, &mut b], Duration::from_secs(2));
        assert!(took < Duration::from_secs(4), "{took:?}");
        assert!(a.pid().is_none() && b.pid().is_none());
    }

    #[test]
    fn sanitize_escapes_control_chars() {
        assert_eq!(sanitize("a\u{1b}[2Jb\rc"), "a\\u{1b}[2Jb\\rc");
        assert!(sanitize(&"x".repeat(2000)).ends_with("..."));
    }
}
