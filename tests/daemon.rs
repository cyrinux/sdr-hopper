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
    let code = wait_exit(&mut c, Duration::from_secs(10));
    let took = t0.elapsed();
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(code, Some(0), "{log}");
    assert!(
        took < Duration::from_secs(4),
        "shutdown took {took:?}\n{log}"
    );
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
    assert!(
        took < Duration::from_secs(4),
        "shutdown took {took:?}\n{log}"
    );
}
