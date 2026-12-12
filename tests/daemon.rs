// SPDX-License-Identifier: GPL-3.0-or-later
//! Process-level tests of the daemon binary with stub decoders.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;

fn workdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sdrh-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn script(dir: &Path, name: &str, body: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(&p, perm).unwrap();
    p.display().to_string()
}

fn config(dir: &Path, readsb: &str, rtl433: &str, port: u16) -> PathBuf {
    let cfg = serde_json::json!({
        "mode": "adsb_only",
        "readsb": {"path": readsb, "json_dir": dir.join("json")},
        "rtl433": {"path": rtl433},
        "http": {"port": port},
        "state_file": dir.join("state.json"),
    });
    let p = dir.join("cfg.json");
    std::fs::write(&p, cfg.to_string()).unwrap();
    p
}

fn start(cfg: &Path, radio: &str, log: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_sdr-hopper"))
        .args(["--config", &cfg.display().to_string(), "--radio", radio])
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(log).unwrap())
        .spawn()
        .unwrap()
}

/// The daemon's own shutdown deadline (3.5 s) plus its exit watchdog margin.
const SHUTDOWN_BUDGET_S: f64 = 4.0;

/// Seconds since midnight UTC of a log line starting with an RFC 3339
/// timestamp (`2026-12-11T23:06:51.692784Z  INFO ...`).
fn log_time(line: &str) -> Option<f64> {
    let t = line.get(11..line.find('Z')?)?;
    let mut it = t.split(':');
    let (h, m, s) = (it.next()?, it.next()?, it.next()?);
    Some(h.parse::<f64>().ok()? * 3600.0 + m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?)
}

/// How long the daemon itself took, from "signal: stopping" to its last log
/// line, as stamped by the daemon.
fn logged_shutdown_s(log: &str) -> Option<f64> {
    let start = log
        .lines()
        .find(|l| l.contains("signal: stopping"))
        .and_then(log_time)?;
    let end = log.lines().rev().find_map(log_time)?;
    let d = end - start;
    Some(if d < 0.0 { d + 86400.0 } else { d })
}

/// Bounds a SIGTERM shutdown two ways:
/// - the daemon's own timestamps must fit the budget (the property under
///   test, independent of machine load);
/// - the wall-clock time seen here must too, times `SDRH_TEST_TIME_SLACK`
///   (default 1). Instrumented builds set it: llvm-cov writes its profile at
///   exit, after the daemon's last log line, which takes seconds on a slow
///   CI runner.
fn assert_bounded_shutdown(took: Duration, log: &str) {
    let logged = logged_shutdown_s(log).unwrap_or_else(|| panic!("no shutdown in log\n{log}"));
    assert!(
        logged < SHUTDOWN_BUDGET_S,
        "daemon logged a {logged:.3} s shutdown\n{log}"
    );
    let slack: f64 = std::env::var("SDRH_TEST_TIME_SLACK")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v: &f64| *v >= 1.0)
        .unwrap_or(1.0);
    assert!(
        took.as_secs_f64() < SHUTDOWN_BUDGET_S * slack,
        "shutdown took {took:?} (slack {slack})\n{log}"
    );
}

fn wait_exit(c: &mut Child, limit: Duration) -> Option<i32> {
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        if let Some(s) = c.try_wait().unwrap() {
            return s.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = c.kill();
    None
}

#[test]
fn sigterm_stops_everything_within_4_s_even_with_stubborn_children() {
    let d = workdir("stop");
    let readsb = script(
        &d,
        "readsb",
        "trap '' TERM; cat > /dev/null; while :; do sleep 0.05; done",
    );
    let rtl433 = script(&d, "rtl_433", "trap '' TERM; while :; do sleep 0.05; done");
    let cfg = config(&d, &readsb, &rtl433, 0);
    let mut c = start(&cfg, "sim:period=8", &d.join("log"));
    std::thread::sleep(Duration::from_millis(1500));
    let t0 = Instant::now();
    kill(Pid::from_raw(c.id() as i32), Signal::SIGTERM).unwrap();
    let code = wait_exit(&mut c, Duration::from_secs(20));
    let took = t0.elapsed();
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(code, Some(0), "{log}");
    assert_bounded_shutdown(took, &log);
    assert!(log.contains("readsb: started pid"), "{log}");
    assert!(d.join("state.json").exists(), "state saved on exit");
}

#[test]
fn radio_loss_exits_non_zero() {
    let d = workdir("loss");
    let readsb = script(&d, "readsb", "exec cat > /dev/null");
    let rtl433 = script(&d, "rtl_433", "exec sleep 1000");
    let cfg = config(&d, &readsb, &rtl433, 0);
    std::fs::write(d.join("short.cu8"), vec![127u8; 32768 * 40]).unwrap();
    let radio = format!("file:{}", d.join("short").display());
    let mut c = start(&cfg, &radio, &d.join("log"));
    let code = wait_exit(&mut c, Duration::from_secs(20));
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(code, Some(2), "{log}");
    assert!(log.contains("radio stream ended"), "{log}");
}

#[test]
fn bad_config_is_rejected_with_the_key_name() {
    let d = workdir("badcfg");
    let p = d.join("cfg.json");
    std::fs::write(&p, r#"{"mqtt":{"host":"broker,retain=1"}}"#).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sdr-hopper"))
        .args(["--config", &p.display().to_string()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("mqtt.host"), "{err}");
}

#[test]
fn sigterm_is_quick_with_the_mqtt_broker_unreachable() {
    let d = workdir("mqdown");
    let readsb = script(&d, "readsb", "exec cat > /dev/null");
    let rtl433 = script(&d, "rtl_433", "exec sleep 1000");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = serde_json::json!({
        "mode": "adsb_only",
        "readsb": {"path": readsb, "json_dir": d.join("json")},
        "rtl433": {"path": rtl433},
        "mqtt": {"host": "127.0.0.1", "port": port},
        "http": {"port": 0},
        "state_file": d.join("state.json"),
    });
    let p = d.join("cfg.json");
    std::fs::write(&p, cfg.to_string()).unwrap();
    let mut c = start(&p, "sim:period=8", &d.join("log"));
    std::thread::sleep(Duration::from_millis(3000));
    let t0 = Instant::now();
    kill(Pid::from_raw(c.id() as i32), Signal::SIGTERM).unwrap();
    let code = wait_exit(&mut c, Duration::from_secs(20));
    let took = t0.elapsed();
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(code, Some(0), "{log}");
    assert_bounded_shutdown(took, &log);
}

fn mode_config(dir: &Path, mode: &str, readsb: &str, rtl433: &str) -> PathBuf {
    let p = config(dir, readsb, rtl433, 0);
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    v["mode"] = mode.into();
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

fn sigterm_and_time(c: &mut Child) -> (Option<i32>, Duration) {
    let t0 = Instant::now();
    kill(Pid::from_raw(c.id() as i32), Signal::SIGTERM).unwrap();
    let code = wait_exit(c, Duration::from_secs(15));
    (code, t0.elapsed())
}

fn wait_log(log: &Path, needle: &str, limit: Duration) -> String {
    let t0 = Instant::now();
    loop {
        let s = std::fs::read_to_string(log).unwrap_or_default();
        if s.contains(needle) || t0.elapsed() > limit {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Review H1 reproduction: a local process other than our rtl_433 connects
/// to the rtl_tcp port first and never reads. It must be refused (so
/// rtl_433 still gets the stream) and must not block shutdown.
#[test]
fn a_foreign_stalled_rtl_tcp_client_is_refused_and_shutdown_stays_quick() {
    let d = workdir("stall433");
    let readsb = script(&d, "readsb", "exec cat > /dev/null");
    // rtl_433 stub: waits so the intruder connects first, then reads its
    // stream forever (like the real decoder).
    let rtl433 = script(
        &d,
        "rtl_433",
        r#"sleep 1; exec python3 -c '
import socket, sys, time
dev = sys.argv[sys.argv.index("-d") + 1].split(":")
s = socket.create_connection((dev[1], int(dev[2])))
while s.recv(65536):
    pass
time.sleep(1000)
' "$@""#,
    );
    if Command::new("python3").arg("-V").output().is_err() {
        eprintln!("python3 not found: skipped");
        return;
    }
    let cfg = mode_config(&d, "rtl433_only", &readsb, &rtl433);
    let log = d.join("log");
    let mut c = start(&cfg, "sim:period=8", &log);
    let s = wait_log(&log, "rtl_tcp port ", Duration::from_secs(5));
    let port: u16 = s
        .split("rtl_tcp port ")
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .and_then(|p| p.parse().ok())
        .expect("port in the log");
    let intruder = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let s = wait_log(&log, "rtl_tcp client connected", Duration::from_secs(5));
    assert!(s.contains("refused a connection"), "{s}");
    // A second intruder once rtl_433 is streaming must not take over the
    // stream: with the old code it replaced rtl_433, and its stalled socket
    // could block the writer and shutdown forever.
    // Tiny receive buffer, never read (the unit test in rtltcp.rs covers
    // the blocked-writer case deterministically).
    let mut late = Command::new("python3")
        .args([
            "-c",
            "import socket,sys,time\n\
             s=socket.socket()\n\
             s.setsockopt(socket.SOL_SOCKET,socket.SO_RCVBUF,4096)\n\
             s.connect(('127.0.0.1',int(sys.argv[1])))\n\
             time.sleep(60)",
            &port.to_string(),
        ])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let s = std::fs::read_to_string(&log).unwrap();
    assert!(!s.contains("replaces the previous one"), "{s}");
    let (code, took) = sigterm_and_time(&mut c);
    let _ = late.kill();
    let _ = late.wait();
    drop(intruder);
    let s = std::fs::read_to_string(&log).unwrap();
    assert_eq!(code, Some(0), "{s}");
    assert_bounded_shutdown(took, &s);
}

/// Review H2: a radio whose stop() hangs (wedged USB device) must not hold
/// the process past the shutdown deadline.
#[test]
fn sigterm_is_bounded_with_a_wedged_radio() {
    let d = workdir("wedged");
    let readsb = script(&d, "readsb", "exec cat > /dev/null");
    let rtl433 = script(&d, "rtl_433", "exec sleep 1000");
    let cfg = config(&d, &readsb, &rtl433, 0);
    let mut c = start(&cfg, "sim:period=8,stop_hang_s=30", &d.join("log"));
    std::thread::sleep(Duration::from_millis(1500));
    let (code, took) = sigterm_and_time(&mut c);
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(code, Some(0), "{log}");
    assert_bounded_shutdown(took, &log);
    assert!(
        d.join("state.json").exists(),
        "state saved before the radio stop"
    );
}

/// Review LOW 1: an rtl_433 that runs without an rtl_tcp connection is
/// restarted, and the server accepts the new process.
#[test]
fn an_unconnected_rtl_433_is_restarted_and_reaccepted() {
    if Command::new("python3").arg("-V").output().is_err() {
        eprintln!("python3 not found: skipped");
        return;
    }
    let d = workdir("rearm");
    let readsb = script(&d, "readsb", "exec cat > /dev/null");
    let marker = d.join("first-run");
    // First run: never connects. Later runs: connect and read.
    let rtl433 = script(
        &d,
        "rtl_433",
        &format!(
            r#"if [ ! -e {m} ]; then : > {m}; exec sleep 1000; fi
exec python3 -c '
import socket, sys
dev = sys.argv[sys.argv.index("-d") + 1].split(":")
s = socket.create_connection((dev[1], int(dev[2])))
while s.recv(65536):
    pass
' "$@""#,
            m = marker.display()
        ),
    );
    let cfg = mode_config(&d, "rtl433_only", &readsb, &rtl433);
    let log = d.join("log");
    let mut c = start(&cfg, "sim:period=8", &log);
    let s = wait_log(&log, "rtl_tcp client connected", Duration::from_secs(25));
    let (code, _) = sigterm_and_time(&mut c);
    assert!(s.contains("no rtl_tcp connection"), "{s}");
    assert!(s.contains("rtl_tcp client connected"), "{s}");
    assert_eq!(code, Some(0), "{s}");
}

#[test]
fn logged_shutdown_reads_the_daemon_timestamps() {
    let log = "2026-12-11T23:59:59.500000Z  INFO signal: stopping\n\
               2026-12-12T00:00:01.250000Z  INFO stopped in 1.75 s\n";
    let d = logged_shutdown_s(log).unwrap();
    assert!((d - 1.75).abs() < 1e-6, "{d}");
    assert_eq!(logged_shutdown_s("no timestamps\n"), None);
}
