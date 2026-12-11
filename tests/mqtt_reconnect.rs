// SPDX-License-Identifier: GPL-3.0-or-later
//! MQTT against a real mosquitto (skipped when `mosquitto` is not in PATH):
//! after the broker restarts, availability, discovery and the mode
//! subscription are back, and status is not queued while offline.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rumqttc::{Client, Event, MqttOptions, Packet, QoS};
use sdr_hopper::config::{Config, RunMode, TrackCfg};
use sdr_hopper::mqtt::Mqtt;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn broker(port: u16, dir: &std::path::Path) -> Option<Child> {
    let conf = dir.join("m.conf");
    std::fs::write(
        &conf,
        format!("listener {port} 127.0.0.1\nallow_anonymous true\n"),
    )
    .ok()?;
    let c = Command::new("mosquitto")
        .args(["-c", &conf.display().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let t0 = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        if t0.elapsed() > Duration::from_secs(5) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(c)
}

fn wait(f: impl Fn() -> bool, secs: u64) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Retained messages under `filter`, collected for `secs`.
fn retained(port: u16, filter: &str, secs: u64) -> Vec<(String, String)> {
    let mut o = MqttOptions::new(format!("probe-{}", std::process::id()), "127.0.0.1", port);
    o.set_keep_alive(Duration::from_secs(5));
    let (c, mut conn) = Client::new(o, 16);
    c.subscribe(filter, QoS::AtLeastOnce).unwrap();
    let mut out = Vec::new();
    let t0 = Instant::now();
    for ev in conn.iter() {
        if let Ok(Event::Incoming(Packet::Publish(p))) = ev {
            out.push((
                p.topic.clone(),
                String::from_utf8_lossy(&p.payload).into_owned(),
            ));
        }
        if t0.elapsed() > Duration::from_secs(secs) {
            break;
        }
    }
    out
}

#[test]
fn reconnect_reannounces_and_resubscribes() {
    if Command::new("mosquitto").arg("-h").output().is_err() {
        eprintln!("mosquitto not in PATH: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("sdrh-mq-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    let mut b = broker(port, &dir).expect("broker");
    let mut c = Config::default();
    c.mqtt.host = "127.0.0.1".into();
    c.mqtt.port = port;
    c.mqtt.status_topic = "t_reconnect".into();
    c.track.push(TrackCfg {
        model: "Th".into(),
        id: Some(7),
        ..TrackCfg::default()
    });
    let m = Mqtt::start(&c).unwrap();
    assert!(wait(|| m.connected(), 10));
    // Broker down: status is not queued; the client notices the loss.
    b.kill().unwrap();
    let _ = b.wait();
    assert!(wait(|| !m.connected(), 70));
    for _ in 0..500 {
        assert!(!m.publish_status("{}"));
    }
    // Broker back (empty, no retained data): everything is re-announced.
    let mut b = broker(port, &dir).expect("broker again");
    assert!(wait(|| m.connected(), 20));
    std::thread::sleep(Duration::from_millis(500));
    let got = retained(port, "#", 2);
    assert!(
        got.iter()
            .any(|(t, p)| t == "t_reconnect/availability" && p == "online"),
        "{got:?}"
    );
    let disc = got
        .iter()
        .filter(|(t, _)| t.starts_with("homeassistant/"))
        .count();
    assert_eq!(disc, 13, "{got:?}");
    // The mode subscription is live again.
    let mut o = MqttOptions::new("cmd-probe", "127.0.0.1", port);
    o.set_keep_alive(Duration::from_secs(5));
    let (pc, mut pconn) = Client::new(o, 8);
    pc.publish("t_reconnect/cmd/mode", QoS::AtLeastOnce, false, "adsb_only")
        .unwrap();
    let t = std::thread::spawn(move || {
        for (i, _) in pconn.iter().enumerate() {
            if i > 6 {
                break;
            }
        }
    });
    assert!(wait(|| m.take_override() == Some(RunMode::AdsbOnly), 5));
    let _ = t.join();
    let t0 = Instant::now();
    m.stop();
    assert!(t0.elapsed() < Duration::from_secs(2));
    let _ = b.kill();
    let _ = b.wait();
}

#[test]
fn stop_is_bounded_with_the_broker_unreachable() {
    let mut c = Config::default();
    c.mqtt.host = "127.0.0.1".into();
    c.mqtt.port = free_port(); // nothing listens there
    let m = Mqtt::start(&c).unwrap();
    std::thread::sleep(Duration::from_millis(1500)); // inside the retry wait
    let t0 = Instant::now();
    m.stop();
    assert!(
        t0.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t0.elapsed()
    );
}
