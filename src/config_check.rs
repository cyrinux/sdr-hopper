// SPDX-License-Identifier: GPL-3.0-or-later
//! Range and consistency checks for a parsed [`Config`].

use std::net::IpAddr;

use crate::config::{invalid, Config, ConfigError, RunMode};
use crate::defaults as d;

type R = Result<(), ConfigError>;

fn range<T: PartialOrd + Copy + std::fmt::Display>(key: &str, v: T, lo: T, hi: T) -> R {
    if v >= lo && v <= hi {
        Ok(())
    } else {
        Err(invalid(key, format!("must be within {lo}..{hi} (got {v})")))
    }
}

fn finite_range(key: &str, v: f64, lo: f64, hi: f64) -> R {
    if v.is_finite() {
        range(key, v, lo, hi)
    } else {
        Err(invalid(key, "must be a finite number"))
    }
}

fn text(key: &str, v: &str, required: bool) -> R {
    if required && v.is_empty() {
        return Err(invalid(key, "is required"));
    }
    if v.len() > d::MAX_STR {
        return Err(invalid(key, format!("is longer than {} bytes", d::MAX_STR)));
    }
    if v.chars().any(char::is_control) {
        return Err(invalid(key, "contains control characters"));
    }
    Ok(())
}

/// A value spliced into rtl_433's `-F mqtt://host:port,opt=...` argument must
/// not contain its separators, or it could inject further options.
fn no_option_separators(key: &str, v: &str) -> R {
    if let Some(c) = v
        .chars()
        .find(|c| matches!(c, ',' | '=' | ' ' | '"' | '\'' | '\\'))
    {
        return Err(invalid(key, format!("must not contain {c:?}")));
    }
    Ok(())
}

/// An MQTT topic prefix: no wildcards, no empty levels.
fn topic_prefix(key: &str, v: &str, required: bool) -> R {
    text(key, v, required)?;
    if v.is_empty() {
        return Ok(());
    }
    if v.contains(['+', '#']) {
        return Err(invalid(key, "must not contain MQTT wildcards + or #"));
    }
    if v.split('/').any(str::is_empty) {
        return Err(invalid(key, "must not have empty topic levels"));
    }
    Ok(())
}

fn args(key: &str, v: &[String]) -> R {
    if v.len() > d::MAX_EXTRA_ARGS {
        return Err(invalid(
            key,
            format!("at most {} entries", d::MAX_EXTRA_ARGS),
        ));
    }
    v.iter().try_for_each(|a| text(key, a, false))
}

fn radio(c: &Config) -> R {
    let r = &c.radio;
    range("radio.device", r.device, 0, 31)?;
    range("radio.ppm", r.ppm, -500, 500)?;
    range("radio.freq_1090", r.freq_1090, 24_000_000, 1_766_000_000)?;
    range("radio.freq_433", r.freq_433, 24_000_000, 1_766_000_000)?;
    range("radio.settle_buffers", r.settle_buffers, 1, 64)?;
    range("radio.clock_slip_ms", r.clock_slip_ms, 20, 5000)
}

fn readsb(c: &Config) -> R {
    let r = &c.readsb;
    text("readsb.path", &r.path, true)?;
    text("readsb.json_dir", &r.json_dir, true)?;
    range("readsb.beast_port", r.beast_port, 1, 65535)?;
    match (r.lat, r.lon) {
        (Some(lat), Some(lon)) => {
            finite_range("readsb.lat", lat, -90.0, 90.0)?;
            finite_range("readsb.lon", lon, -180.0, 180.0)?;
        }
        (None, None) => {}
        _ => {
            return Err(invalid(
                "readsb.lat",
                "and readsb.lon must both be set or both null",
            ))
        }
    }
    args("readsb.extra_args", &r.extra_args)
}

fn rtl433(c: &Config) -> R {
    let r = &c.rtl433;
    text("rtl433.path", &r.path, true)?;
    if r.protocols.len() > d::MAX_PROTOCOLS {
        return Err(invalid(
            "rtl433.protocols",
            format!("at most {} entries", d::MAX_PROTOCOLS),
        ));
    }
    for p in &r.protocols {
        range("rtl433.protocols[]", *p, 1, 9999)?;
    }
    if !matches!(r.convert.as_str(), "si" | "customary" | "native") {
        return Err(invalid("rtl433.convert", "must be si, customary or native"));
    }
    finite_range("rtl433.digital_gain", r.digital_gain, 0.1, 32.0)?;
    topic_prefix("rtl433.mqtt_base", &r.mqtt_base, false)?;
    no_option_separators("rtl433.mqtt_base", &r.mqtt_base)?;
    args("rtl433.extra_args", &r.extra_args)
}

fn mqtt(c: &Config) -> R {
    let m = &c.mqtt;
    text("mqtt.host", &m.host, false)?;
    no_option_separators("mqtt.host", &m.host)?;
    if m.host.contains(['/', ':']) && m.host.parse::<IpAddr>().is_err() {
        return Err(invalid("mqtt.host", "must be a host name or IP address"));
    }
    range("mqtt.port", m.port, 1, 65535)?;
    text("mqtt.username", &m.username, false)?;
    text("mqtt.password", &m.password, false)?;
    topic_prefix("mqtt.status_topic", &m.status_topic, true)?;
    topic_prefix("mqtt.discovery_prefix", &m.discovery_prefix, true)
}

fn tracks(c: &Config) -> R {
    if c.track.len() > d::MAX_TRACK {
        return Err(invalid(
            "track",
            format!("at most {} entries", d::MAX_TRACK),
        ));
    }
    if c.mode == RunMode::Auto && c.track.is_empty() {
        return Err(invalid(
            "track",
            "needs at least one entry in mode auto (the rtl_433 model and id of your sensor)",
        ));
    }
    for (i, t) in c.track.iter().enumerate() {
        text(&format!("track[{i}].model"), &t.model, true)?;
        if let Some(id) = t.id {
            range(&format!("track[{i}].id"), id, 0, 1_000_000_000_000_000)?;
        }
        if let Some(ch) = t.channel {
            range(&format!("track[{i}].channel"), ch, 0, 255)?;
        }
        range(&format!("track[{i}].burst_ms"), t.burst_ms, 10, 5000)?;
    }
    Ok(())
}

fn learner(c: &Config) -> R {
    let l = &c.learner;
    finite_range("learner.period_min_s", l.period_min_s, 1.0, 3600.0)?;
    finite_range("learner.period_max_s", l.period_max_s, 1.0, 3600.0)?;
    range("learner.acq_hits", l.acq_hits, 3, d::ACQ_KEEP as u32)?;
    finite_range("learner.acq_sigma_s", l.acq_sigma_s, 0.005, 2.0)?;
    finite_range("learner.margin_min_s", l.margin_min_s, 0.01, 30.0)?;
    finite_range("learner.margin_max_s", l.margin_max_s, 0.01, 60.0)?;
    range("learner.latency_ms", l.latency_ms, 0, 5000)?;
    finite_range("learner.max_433_duty", l.max_433_duty, 0.001, 1.0)?;
    finite_range("learner.min_1090_duty", l.min_1090_duty, 0.0, 0.999)?;
    finite_range("learner.search_max_s", l.search_max_s, 10.0, 86400.0)?;
    finite_range("learner.search_retry_s", l.search_retry_s, 0.0, 86400.0)?;
    finite_range(
        "learner.verify_every_s",
        l.verify_every_s,
        0.0,
        7.0 * 86400.0,
    )?;
    finite_range(
        "learner.state_max_age_s",
        l.state_max_age_s,
        0.0,
        30.0 * 86400.0,
    )?;
    if l.period_min_s >= l.period_max_s {
        return Err(invalid(
            "learner.period_min_s",
            "must be < learner.period_max_s",
        ));
    }
    if l.margin_min_s > l.margin_max_s {
        return Err(invalid(
            "learner.margin_min_s",
            "must be <= learner.margin_max_s",
        ));
    }
    Ok(())
}

fn http(c: &Config) -> R {
    if c.http.port != 0 && c.http.bind.parse::<IpAddr>().is_err() {
        return Err(invalid(
            "http.bind",
            format!("is not an IP address: {:?}", c.http.bind),
        ));
    }
    text("http.cors_origin", &c.http.cors_origin, false)?;
    text("http.web_dir", &c.http.web_dir, false)?;
    text("state_file", &c.state_file, false)
}

pub fn validate(c: &Config) -> R {
    radio(c)?;
    readsb(c)?;
    rtl433(c)?;
    mqtt(c)?;
    learner(c)?;
    http(c)?;
    tracks(c)
}
