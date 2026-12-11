// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for config parsing and validation.

use crate::config::{Config, ConfigError, FillerKind, Gain, LogLevel, RunMode};

fn err(json: &str) -> String {
    match Config::parse(json) {
        Err(ConfigError::Invalid { key, why }) => format!("{key} {why}"),
        Err(e) => e.to_string(),
        Ok(_) => panic!("accepted {json}"),
    }
}

const TRACK: &str = r#""track":[{"model":"Th","id":7}]"#;

#[test]
fn defaults_are_generic_and_need_a_track_in_auto() {
    let c = Config::default();
    assert!(c.track.is_empty());
    assert!(c.rtl433.protocols.is_empty());
    assert_eq!(c.http.bind, "127.0.0.1");
    assert!(c.http.cors_origin.is_empty());
    assert!(err("{}").starts_with("track needs at least one entry"));
    let c = Config::parse(&format!("{{{TRACK}}}")).unwrap();
    assert_eq!(c.track[0].burst_ms, 150);
    assert!(c.track[0].required && c.track[0].channel.is_none());
    assert_eq!(
        Config::parse(r#"{"mode":"adsb_only"}"#).unwrap().mode,
        RunMode::AdsbOnly
    );
}

#[test]
fn full_document() {
    let c = Config::parse(&format!(
        r#"{{"mode":"rtl433_only","log_level":"debug",
        "radio":{{"device":1,"ppm":-3,"gain_1090":38.6,"gain_433":"max","bias_tee":true,"settle_buffers":3}},
        "readsb":{{"enabled":false,"lat":48.5,"lon":2.25,"extra_args":["--x"]}},
        "rtl433":{{"protocols":[215,12],"convert":"customary","digital_gain":2,"filler":"silence","mqtt_base":"rtl_433/a"}},
        "mqtt":{{"host":"10.0.0.1","port":1884,"username":"u","password":"p","discovery":false}},
        "learner":{{"period_min_s":4,"acq_hits":6}},"http":{{"port":0}},"state_file":"",{TRACK}}}"#
    ))
    .unwrap();
    assert_eq!(c.mode, RunMode::Rtl433Only);
    assert_eq!(c.log_level, LogLevel::Debug);
    assert_eq!(c.radio.gain_1090, Gain::Tenths(386));
    assert_eq!(c.radio.gain_433, Gain::Max);
    assert_eq!(c.readsb.lat, Some(48.5));
    assert_eq!(c.rtl433.filler, FillerKind::Silence);
    assert_eq!(c.rtl433.protocols, vec![215, 12]);
    assert_eq!(c.learner.acq_hits, 6);
    assert!(!format!("{:?}", c.mqtt).contains("\"p\""));
}

#[test]
fn gains_as_strings() {
    let c = Config::parse(&format!(
        r#"{{"radio":{{"gain_1090":"38.6","gain_433":"auto"}},{TRACK}}}"#
    ))
    .unwrap();
    assert_eq!(
        (c.radio.gain_1090, c.radio.gain_433),
        (Gain::Tenths(386), Gain::Auto)
    );
    assert!(err(r#"{"radio":{"gain_1090":"38x"}}"#).contains("bad gain"));
    assert!(err(r#"{"radio":{"gain_1090":70}}"#).contains("0..60"));
}

#[test]
fn rejects_unknown_keys_and_bad_ranges() {
    assert!(err(r#"{"radoi":{}}"#).contains("unknown field"));
    assert!(err(r#"{"radio":{"devcie":0}}"#).contains("unknown field"));
    assert!(err(r#"{"radio":{"settle_buffers":0}}"#).starts_with("radio.settle_buffers"));
    assert!(err(r#"{"radio":{"ppm":900}}"#).starts_with("radio.ppm"));
    assert!(err(r#"{"readsb":{"lat":1}}"#).contains("both"));
    assert!(err(r#"{"readsb":{"lat":91,"lon":0}}"#).starts_with("readsb.lat"));
    assert!(err(r#"{"rtl433":{"convert":"metric"}}"#).starts_with("rtl433.convert"));
    assert!(err(r#"{"rtl433":{"protocols":[0]}}"#).starts_with("rtl433.protocols"));
    assert!(err(r#"{"learner":{"period_min_s":50,"period_max_s":40}}"#)
        .starts_with("learner.period_min_s"));
    assert!(err(r#"{"learner":{"margin_min_s":5,"margin_max_s":4}}"#)
        .starts_with("learner.margin_min_s"));
    assert!(err(r#"{"track":[{"model":""}]}"#).starts_with("track[0].model"));
    assert!(err(r#"{"track":[{"model":"a","channel":300}]}"#).starts_with("track[0].channel"));
    assert!(err(r#"{"track":[{"model":"a","burst_ms":1}]}"#).starts_with("track[0].burst_ms"));
    let nine = [r#"{"model":"a"}"#; 9].join(",");
    assert!(err(&format!(r#"{{"track":[{nine}]}}"#)).starts_with("track at most 8"));
    assert!(err(&format!(r#"{{"http":{{"bind":"localhost"}},{TRACK}}}"#)).starts_with("http.bind"));
    assert!(err("[1]").contains("invalid configuration"));
}

#[test]
fn rejects_option_injection_and_bad_topics() {
    assert!(err(r#"{"mqtt":{"host":"b,retain=1"}}"#).starts_with("mqtt.host"));
    assert!(err(r#"{"mqtt":{"host":"b/x"}}"#).starts_with("mqtt.host"));
    assert!(err(r#"{"rtl433":{"mqtt_base":"a,devices=x"}}"#).starts_with("rtl433.mqtt_base"));
    assert!(err(r#"{"rtl433":{"mqtt_base":"a/#"}}"#).starts_with("rtl433.mqtt_base"));
    assert!(err(r#"{"mqtt":{"status_topic":"a//b"}}"#).starts_with("mqtt.status_topic"));
    assert!(err(r#"{"mqtt":{"discovery_prefix":""}}"#).starts_with("mqtt.discovery_prefix"));
    assert!(err(r#"{"mqtt":{"password":"a\nb"}}"#).starts_with("mqtt.password"));
    let c = Config::parse(&format!(
        r#"{{"mqtt":{{"host":"fd00::1","password":"p\\a\"s"}},{TRACK}}}"#
    ))
    .unwrap();
    assert_eq!(c.mqtt.password, "p\\a\"s");
}

#[test]
fn load_reports_missing_file() {
    let e = Config::load(std::path::Path::new("/nonexistent/cfg.json")).unwrap_err();
    assert!(e.to_string().contains("cannot read /nonexistent/cfg.json"));
    assert_eq!(RunMode::parse(" auto "), Some(RunMode::Auto));
    assert_eq!(RunMode::parse("x"), None);
    assert_eq!(RunMode::Rtl433Only.name(), "rtl433_only");
}
