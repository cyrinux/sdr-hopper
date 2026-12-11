// SPDX-License-Identifier: GPL-3.0-or-later
//! Status snapshot (served on /status and published over MQTT) and the Home
//! Assistant MQTT discovery documents.

use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{Config, MqttCfg};
use crate::defaults::VERSION;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DevStatus {
    pub model: String,
    /// Configured id (`None`: any).
    pub id: Option<i64>,
    /// Id currently followed; differs from `id` after a battery change.
    pub matched_id: Option<i64>,
    pub state: &'static str,
    /// 0 when unknown.
    pub period_s: f64,
    pub phase_sigma_ms: f64,
    pub margin_ms: f64,
    pub next_window_in_s: Option<f64>,
    pub hits: u64,
    pub misses: u64,
    pub consecutive_misses: u32,
    pub hit_rate: f64,
    pub decodes: u64,
    pub last_decode_age_s: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Duty {
    pub adsb_5m: f64,
    pub rtl433_5m: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RadioStatus {
    pub band: &'static str,
    pub t_switch_ms: f64,
    pub last_call_ms: f64,
    pub retunes: u64,
    pub retune_errors: u64,
    pub clock_slips: u64,
    pub dropped_1090: u64,
    pub dropped_433: u64,
    pub buffers: u64,
    pub buffers_1090: u64,
    pub buffers_433: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ChildStatus {
    /// 0 when not running.
    pub pid: u32,
    pub restarts: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Children {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readsb: Option<ChildStatus>,
    pub rtl_433: ChildStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LineStats {
    pub lines: u64,
    pub other_events: u64,
    /// rtl_tcp connections refused because they were not from rtl_433.
    pub rtl_tcp_rejected: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Status {
    pub mode: &'static str,
    #[serde(rename = "override")]
    pub override_mode: &'static str,
    pub uptime_s: u64,
    pub duty: Duty,
    pub radio: RadioStatus,
    pub devices: Vec<DevStatus>,
    pub children: Children,
    pub rtl_433: LineStats,
}

impl Status {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

/// Global sensors: key, name, template, unit, icon.
const GLOBAL: &[(&str, &str, &str, Option<&str>, &str)] = &[
    (
        "mode",
        "Mode",
        "{{ value_json.mode }}",
        None,
        "mdi:radio-tower",
    ),
    (
        "duty_433",
        "433 MHz duty",
        "{{ (value_json.duty.rtl433_5m * 100) | round(1) }}",
        Some("%"),
        "mdi:percent",
    ),
    (
        "duty_1090",
        "1090 MHz duty",
        "{{ (value_json.duty.adsb_5m * 100) | round(1) }}",
        Some("%"),
        "mdi:airplane",
    ),
    (
        "clock_slips",
        "Clock slips",
        "{{ value_json.radio.clock_slips }}",
        None,
        "mdi:clock-alert",
    ),
    (
        "dropped",
        "Dropped buffers",
        "{{ value_json.radio.dropped_1090 + value_json.radio.dropped_433 }}",
        None,
        "mdi:alert",
    ),
    (
        "retune_errors",
        "Retune errors",
        "{{ value_json.radio.retune_errors }}",
        None,
        "mdi:alert",
    ),
];

/// Per-device sensors; `{i}` is the device index.
const PER_DEV: &[(&str, &str, &str, Option<&str>, &str)] = &[
    (
        "period",
        "period",
        "{{ value_json.devices[{i}].period_s | round(4) }}",
        Some("s"),
        "mdi:timer-sync",
    ),
    (
        "phase_sigma",
        "phase sigma",
        "{{ value_json.devices[{i}].phase_sigma_ms | round(1) }}",
        Some("ms"),
        "mdi:sigma",
    ),
    (
        "hit_rate",
        "hit rate",
        "{{ (value_json.devices[{i}].hit_rate * 100) | round(1) }}",
        Some("%"),
        "mdi:target",
    ),
    (
        "consecutive_misses",
        "consecutive misses",
        "{{ value_json.devices[{i}].consecutive_misses }}",
        None,
        "mdi:close-circle",
    ),
    (
        "matched_id",
        "matched id",
        "{{ value_json.devices[{i}].matched_id }}",
        None,
        "mdi:identifier",
    ),
    (
        "last_decode_age",
        "last decode age",
        "{{ value_json.devices[{i}].last_decode_age_s }}",
        Some("s"),
        "mdi:clock-outline",
    ),
];

fn base_doc(m: &MqttCfg, uid: &str, name: &str) -> Value {
    json!({
        "name": name,
        "unique_id": uid,
        "state_topic": format!("{}/status", m.status_topic),
        "availability_topic": format!("{}/availability", m.status_topic),
        "device": {
            "identifiers": [m.status_topic],
            "name": "SDR Hopper",
            "model": "sdr-hopper",
            "sw_version": VERSION,
        },
    })
}

fn sensor(
    m: &MqttCfg,
    uid: &str,
    name: &str,
    tmpl: &str,
    unit: Option<&str>,
    icon: &str,
) -> (String, String) {
    let mut o = base_doc(m, uid, name);
    o["value_template"] = tmpl.into();
    if let Some(u) = unit {
        o["unit_of_measurement"] = u.into();
    }
    o["icon"] = icon.into();
    (
        format!("{}/sensor/{uid}/config", m.discovery_prefix),
        o.to_string(),
    )
}

/// Every discovery document as (topic, payload).
pub fn discovery_docs(c: &Config) -> Vec<(String, String)> {
    let m = &c.mqtt;
    let mut out: Vec<(String, String)> = GLOBAL
        .iter()
        .map(|(k, n, t, u, i)| sensor(m, &format!("{}_{k}", m.status_topic), n, t, *u, i))
        .collect();
    for (d, tr) in c.track.iter().enumerate() {
        let id = tr.id.map_or_else(|| "any".to_string(), |v| v.to_string());
        for (k, n, t, u, i) in PER_DEV {
            let uid = format!("{}_{d}_{k}", m.status_topic);
            let name = format!("{} {id} {n}", tr.model);
            out.push(sensor(
                m,
                &uid,
                &name,
                &t.replace("{i}", &d.to_string()),
                *u,
                i,
            ));
        }
    }
    let uid = format!("{}_override", m.status_topic);
    let mut o = base_doc(m, &uid, "Mode override");
    o["command_topic"] = format!("{}/cmd/mode", m.status_topic).into();
    o["value_template"] = "{{ value_json.override }}".into();
    o["options"] = json!(["auto", "adsb_only", "rtl433_only"]);
    out.push((
        format!("{}/select/{uid}/config", m.discovery_prefix),
        o.to_string(),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TrackCfg;

    #[test]
    fn status_json_shape() {
        let s = Status {
            mode: "locked",
            override_mode: "auto",
            uptime_s: 12,
            devices: vec![DevStatus {
                model: "Emax-W6".into(),
                id: Some(1),
                state: "locked",
                last_decode_age_s: Some(3.5),
                ..DevStatus::default()
            }],
            children: Children {
                readsb: Some(ChildStatus {
                    pid: 31,
                    restarts: 0,
                }),
                ..Children::default()
            },
            ..Status::default()
        };
        let v: Value = serde_json::from_str(&s.to_json()).unwrap();
        assert_eq!(v["mode"], "locked");
        assert_eq!(v["override"], "auto");
        assert_eq!(v["uptime_s"], 12);
        assert!(v["devices"][0]["next_window_in_s"].is_null());
        assert_eq!(v["devices"][0]["last_decode_age_s"], 3.5);
        assert_eq!(v["children"]["readsb"]["pid"], 31);
        assert!(v["radio"]["buffers_1090"].is_number());
    }

    #[test]
    fn discovery_documents() {
        let mut c = Config::default();
        c.track.push(TrackCfg {
            model: "Th".into(),
            id: Some(7),
            ..TrackCfg::default()
        });
        let docs = discovery_docs(&c);
        assert_eq!(docs.len(), 13);
        let mut selects = 0;
        for (topic, doc) in &docs {
            let v: Value = serde_json::from_str(doc).unwrap();
            assert!(topic.starts_with("homeassistant/") && topic.ends_with("/config"));
            assert!(v["unique_id"].is_string());
            assert_eq!(v["state_topic"], "sdr_hopper/status");
            if v.get("command_topic").is_some() {
                selects += 1;
                assert_eq!(v["command_topic"], "sdr_hopper/cmd/mode");
            }
        }
        assert_eq!(selects, 1);
        let (topic, doc) = &docs[6];
        assert!(topic.contains("sdr_hopper_0_period"));
        assert!(doc.contains("devices[0].period_s"));
        assert!(doc.contains("\"name\":\"Th 7 period\""));
    }
}
