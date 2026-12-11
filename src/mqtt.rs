// SPDX-License-Identifier: GPL-3.0-or-later
//! MQTT: retained status, availability (LWT), Home Assistant discovery and
//! the mode override command. The network runs on its own thread; the
//! control loop only enqueues with `try_publish`, which never blocks.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rumqttc::{Client, Connection, Event, LastWill, MqttOptions, Packet, QoS};
use tracing::{info, warn};

use crate::config::{Config, RunMode};
use crate::status::discovery_docs;

const KEEPALIVE: Duration = Duration::from_secs(30);
const RECONNECT_WAIT: Duration = Duration::from_secs(5);
const QUEUE: usize = 64;

pub struct Mqtt {
    client: Client,
    status_topic: String,
    override_req: Arc<Mutex<Option<RunMode>>>,
    thread: Option<JoinHandle<()>>,
}

/// Parses a payload of `<status_topic>/cmd/mode`. Never logs it raw.
pub fn parse_mode(payload: &[u8]) -> Option<RunMode> {
    std::str::from_utf8(payload).ok().and_then(RunMode::parse)
}

impl Mqtt {
    /// `None` when `mqtt.host` is empty (MQTT disabled).
    pub fn start(c: &Config) -> Option<Mqtt> {
        let m = &c.mqtt;
        if m.host.is_empty() {
            info!("mqtt: disabled (no host)");
            return None;
        }
        let id = format!(
            "{}-{}",
            m.status_topic.replace('/', "_"),
            std::process::id()
        );
        let mut o = MqttOptions::new(id, m.host.clone(), m.port);
        o.set_keep_alive(KEEPALIVE);
        if !m.username.is_empty() {
            o.set_credentials(m.username.clone(), m.password.clone());
        }
        let avail = format!("{}/availability", m.status_topic);
        o.set_last_will(LastWill::new(&avail, "offline", QoS::AtLeastOnce, true));
        let (client, conn) = Client::new(o, QUEUE);
        let override_req = Arc::new(Mutex::new(None));
        let ctx = NetCtx {
            client: client.clone(),
            cmd_topic: format!("{}/cmd/mode", m.status_topic),
            avail,
            discovery: if m.discovery {
                discovery_docs(c)
            } else {
                Vec::new()
            },
            override_req: override_req.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("mqtt".into())
            .spawn(move || net_loop(conn, &ctx))
            .map_err(|e| warn!("mqtt: cannot start its thread: {e}"))
            .ok();
        Some(Mqtt {
            client,
            status_topic: m.status_topic.clone(),
            override_req,
            thread,
        })
    }

    /// Retained status; dropped (not queued) while the queue is full.
    pub fn publish_status(&self, json: &str) {
        let t = format!("{}/status", self.status_topic);
        if self
            .client
            .try_publish(t, QoS::AtMostOnce, true, json.as_bytes().to_vec())
            .is_err()
        {
            tracing::debug!("mqtt: status not queued (offline or queue full)");
        }
    }

    /// Mode requested over MQTT since the last call.
    pub fn take_override(&self) -> Option<RunMode> {
        self.override_req
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn stop(mut self) {
        let t = format!("{}/availability", self.status_topic);
        let _ = self
            .client
            .try_publish(t, QoS::AtLeastOnce, true, "offline");
        std::thread::sleep(Duration::from_millis(200));
        let _ = self.client.try_disconnect();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

struct NetCtx {
    client: Client,
    cmd_topic: String,
    avail: String,
    discovery: Vec<(String, String)>,
    override_req: Arc<Mutex<Option<RunMode>>>,
}

fn on_connect(ctx: &NetCtx) {
    info!("mqtt: connected");
    let c = &ctx.client;
    let _ = c.try_publish(&ctx.avail, QoS::AtLeastOnce, true, "online");
    for (t, d) in &ctx.discovery {
        let _ = c.try_publish(t, QoS::AtLeastOnce, true, d.as_bytes().to_vec());
    }
    let _ = c.try_subscribe(&ctx.cmd_topic, QoS::AtLeastOnce);
}

fn on_publish(ctx: &NetCtx, topic: &str, payload: &[u8]) {
    if topic != ctx.cmd_topic {
        return;
    }
    match parse_mode(payload) {
        Some(m) => {
            *ctx.override_req.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
        }
        None => warn!(
            "mqtt: ignoring an invalid mode command ({} bytes)",
            payload.len()
        ),
    }
}

fn net_loop(mut conn: Connection, ctx: &NetCtx) {
    for ev in conn.iter() {
        match ev {
            Ok(Event::Incoming(Packet::ConnAck(_))) => on_connect(ctx),
            Ok(Event::Incoming(Packet::Publish(p))) => on_publish(ctx, &p.topic, &p.payload),
            Ok(Event::Outgoing(rumqttc::Outgoing::Disconnect)) => break,
            Ok(_) => {}
            Err(e) => {
                warn!("mqtt: {e}; retrying in {} s", RECONNECT_WAIT.as_secs());
                std::thread::sleep(RECONNECT_WAIT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_payloads() {
        assert_eq!(parse_mode(b"rtl433_only"), Some(RunMode::Rtl433Only));
        assert_eq!(parse_mode(b"auto\n"), Some(RunMode::Auto));
        assert_eq!(parse_mode(b"\xff"), None);
        assert_eq!(parse_mode(b"reboot"), None);
    }

    #[test]
    fn disabled_without_host() {
        assert!(Mqtt::start(&Config::default()).is_none());
    }
}
