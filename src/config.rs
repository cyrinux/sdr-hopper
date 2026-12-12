// SPDX-License-Identifier: GPL-3.0-or-later
//! JSON configuration: parsed over the defaults, then validated. Unknown keys
//! and out-of-range values are errors that name the offending key.

use std::fmt;
use std::path::Path;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize};

use crate::defaults as d;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid configuration: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid configuration: {key} {why}")]
    Invalid { key: String, why: String },
}

pub(crate) fn invalid(key: impl Into<String>, why: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        key: key.into(),
        why: why.into(),
    }
}

/// Tuner gain for one band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum Gain {
    /// Tuner AGC.
    Auto,
    /// Highest gain the tuner supports.
    Max,
    /// Nearest supported step to this value, in tenths of dB.
    Tenths(i32),
}

impl<'de> Deserialize<'de> for Gain {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Gain, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Gain;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("\"auto\", \"max\" or a gain in dB (0 to 60)")
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Gain, E> {
                if (0.0..=60.0).contains(&v) {
                    Ok(Gain::Tenths((v * 10.0).round() as i32))
                } else {
                    Err(E::custom("gain must be within 0..60 dB"))
                }
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Gain, E> {
                self.visit_f64(v as f64)
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Gain, E> {
                self.visit_f64(v as f64)
            }
            // Home Assistant add-on options carry gains as strings.
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Gain, E> {
                match v {
                    "auto" => Ok(Gain::Auto),
                    "max" => Ok(Gain::Max),
                    s => match s.trim().parse::<f64>() {
                        Ok(x) if x.is_finite() => self.visit_f64(x),
                        _ => Err(E::custom(format!(
                            "bad gain {s:?}: {}",
                            "use auto, max or dB"
                        ))),
                    },
                }
            }
        }
        de.deserialize_any(V)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Auto,
    AdsbOnly,
    Rtl433Only,
}

impl RunMode {
    pub fn name(self) -> &'static str {
        match self {
            RunMode::Auto => "auto",
            RunMode::AdsbOnly => "adsb_only",
            RunMode::Rtl433Only => "rtl433_only",
        }
    }

    pub fn parse(s: &str) -> Option<RunMode> {
        match s.trim() {
            "auto" => Some(RunMode::Auto),
            "adsb_only" => Some(RunMode::AdsbOnly),
            "rtl433_only" => Some(RunMode::Rtl433Only),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FillerKind {
    Noise,
    Silence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RadioCfg {
    pub device: u32,
    pub ppm: i32,
    pub gain_1090: Gain,
    pub gain_433: Gain,
    pub freq_1090: u32,
    pub freq_433: u32,
    pub bias_tee: bool,
    pub settle_buffers: u32,
    pub clock_slip_ms: u32,
}

impl Default for RadioCfg {
    fn default() -> Self {
        RadioCfg {
            device: 0,
            ppm: 0,
            gain_1090: Gain::Max,
            gain_433: Gain::Auto,
            freq_1090: d::FREQ_1090,
            freq_433: d::FREQ_433,
            bias_tee: false,
            settle_buffers: d::SETTLE_BUFFERS,
            clock_slip_ms: d::CLOCK_SLIP_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadsbCfg {
    pub enabled: bool,
    pub path: String,
    pub json_dir: String,
    pub beast_port: u16,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub extra_args: Vec<String>,
}

impl Default for ReadsbCfg {
    fn default() -> Self {
        ReadsbCfg {
            enabled: true,
            path: d::READSB_PATH.into(),
            json_dir: d::READSB_JSON_DIR.into(),
            beast_port: d::BEAST_PORT,
            lat: None,
            lon: None,
            extra_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rtl433Cfg {
    pub path: String,
    pub protocols: Vec<u32>,
    pub convert: String,
    pub digital_gain: f64,
    pub filler: FillerKind,
    pub mqtt_base: String,
    pub extra_args: Vec<String>,
}

impl Default for Rtl433Cfg {
    fn default() -> Self {
        Rtl433Cfg {
            path: d::RTL433_PATH.into(),
            protocols: Vec::new(),
            convert: d::RTL433_CONVERT.into(),
            digital_gain: d::DIGITAL_GAIN,
            filler: FillerKind::Noise,
            mqtt_base: String::new(),
            extra_args: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MqttCfg {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub status_topic: String,
    pub discovery: bool,
    pub discovery_prefix: String,
}

impl Default for MqttCfg {
    fn default() -> Self {
        MqttCfg {
            host: String::new(),
            port: d::MQTT_PORT,
            username: String::new(),
            password: String::new(),
            status_topic: d::STATUS_TOPIC.into(),
            discovery: true,
            discovery_prefix: d::DISCOVERY_PREFIX.into(),
        }
    }
}

// The password never reaches a log line, even through {:?}.
impl fmt::Debug for MqttCfg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MqttCfg")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field(
                "password",
                &if self.password.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("status_topic", &self.status_topic)
            .field("discovery", &self.discovery)
            .field("discovery_prefix", &self.discovery_prefix)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrackCfg {
    /// rtl_433 `model`, exactly as printed in its JSON.
    pub model: String,
    /// rtl_433 `id`; `None` matches any id.
    pub id: Option<i64>,
    pub channel: Option<i64>,
    pub burst_ms: u32,
    /// A required device keeps the radio searching until it is locked.
    pub required: bool,
}

impl Default for TrackCfg {
    fn default() -> Self {
        TrackCfg {
            model: String::new(),
            id: None,
            channel: None,
            burst_ms: d::BURST_MS,
            required: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LearnerCfg {
    pub period_min_s: f64,
    pub period_max_s: f64,
    pub acq_hits: u32,
    pub acq_sigma_s: f64,
    pub margin_min_s: f64,
    pub margin_max_s: f64,
    pub latency_ms: u32,
    pub max_433_duty: f64,
    pub min_1090_duty: f64,
    pub search_max_s: f64,
    pub search_retry_s: f64,
    pub verify_every_s: f64,
    pub state_max_age_s: f64,
}

impl Default for LearnerCfg {
    fn default() -> Self {
        LearnerCfg {
            period_min_s: d::PERIOD_MIN_S,
            period_max_s: d::PERIOD_MAX_S,
            acq_hits: d::ACQ_HITS,
            acq_sigma_s: d::ACQ_SIGMA_S,
            margin_min_s: d::MARGIN_MIN_S,
            margin_max_s: d::MARGIN_MAX_S,
            latency_ms: d::LATENCY_MS,
            max_433_duty: d::MAX_433_DUTY,
            min_1090_duty: d::MIN_1090_DUTY,
            search_max_s: d::SEARCH_MAX_S,
            search_retry_s: d::SEARCH_RETRY_S,
            verify_every_s: d::VERIFY_EVERY_S,
            state_max_age_s: d::STATE_MAX_AGE_S,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpCfg {
    /// 0 disables the status server.
    pub port: u16,
    /// Address to listen on. Loopback by default.
    pub bind: String,
    /// Value of Access-Control-Allow-Origin; empty sends no CORS header.
    pub cors_origin: String,
    /// Directory of static files served under `/` (the bundled tar1090
    /// map in the container images). Empty disables it.
    pub web_dir: String,
}

impl Default for HttpCfg {
    fn default() -> Self {
        HttpCfg {
            port: d::HTTP_PORT,
            bind: d::HTTP_BIND.into(),
            cors_origin: String::new(),
            web_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub mode: RunMode,
    pub log_level: LogLevel,
    pub radio: RadioCfg,
    pub readsb: ReadsbCfg,
    pub rtl433: Rtl433Cfg,
    pub mqtt: MqttCfg,
    pub track: Vec<TrackCfg>,
    pub learner: LearnerCfg,
    pub http: HttpCfg,
    /// Empty disables persistence.
    pub state_file: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: RunMode::Auto,
            log_level: LogLevel::Info,
            radio: RadioCfg::default(),
            readsb: ReadsbCfg::default(),
            rtl433: Rtl433Cfg::default(),
            mqtt: MqttCfg::default(),
            track: Vec::new(),
            learner: LearnerCfg::default(),
            http: HttpCfg::default(),
            state_file: d::STATE_FILE.into(),
        }
    }
}

impl Config {
    /// Parses JSON over the defaults and validates the result.
    pub fn parse(json: &str) -> Result<Config, ConfigError> {
        let c: Config = serde_json::from_str(json)?;
        crate::config_check::validate(&c)?;
        Ok(c)
    }

    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let txt = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Config::parse(&txt)
    }
}
