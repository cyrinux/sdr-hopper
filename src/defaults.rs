// SPDX-License-Identifier: GPL-3.0-or-later
//! Every default value and fixed constant of sdr-hopper.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// ---- radio ----
pub const SAMPLE_RATE: u32 = 2_400_000;
pub const USB_BUFFERS: u32 = 15;
/// 16384 IQ samples, 6.83 ms.
pub const USB_BUF_BYTES: usize = 32768;
pub const FREQ_1090: u32 = 1_090_000_000;
pub const FREQ_433: u32 = 433_920_000;
pub const SETTLE_BUFFERS: u32 = 2;
pub const CLOCK_SLIP_MS: u32 = 250;
/// Initial estimate of call + settle (M1: 60-90 ms call).
pub const T_SWITCH_S: f64 = 0.100;
pub const T_SWITCH_EMA_ALPHA: f64 = 0.2;
pub const RETUNE_RETRIES: u32 = 1;

// ---- readsb ----
pub const READSB_PATH: &str = "readsb";
pub const READSB_JSON_DIR: &str = "/run/readsb";
pub const BEAST_PORT: u16 = 30005;
pub const READSB_RING_BYTES: usize = 8 << 20;
pub const READSB_PIPE_BYTES: i32 = 1 << 20;
pub const PAD_VALUE: u8 = 127;

// ---- rtl_433 ----
pub const RTL433_PATH: &str = "rtl_433";
pub const RTL433_CONVERT: &str = "si";
pub const DIGITAL_GAIN: f64 = 3.0;
pub const RTL433_RING_BYTES: usize = 1 << 20;
pub const RTL433_BLOCK_BYTES: usize = 32768;
pub const RTL433_RATE_ARG: &str = "240k";
pub const RTLTCP_TUNER_R820T: u32 = 5;
pub const RTLTCP_GAIN_COUNT: u32 = 29;
pub const RTLTCP_CMD_BYTES: usize = 5;

// ---- decimator / filler ----
pub const DECIM_FACTOR: usize = 10;
pub const FIR_TAPS: usize = 145;
pub const FIR_KAISER_BETA: f64 = 5.65;
pub const FIR_CUTOFF_HZ: f64 = 120_000.0;
pub const FILLER_INITIAL_RMS: f64 = 4.0;
pub const FILLER_WINDOWS: usize = 8;
pub const FILLER_MIN_RMS: f64 = 0.5;

// ---- learner ----
pub const PERIOD_MIN_S: f64 = 8.0;
pub const PERIOD_MAX_S: f64 = 300.0;
pub const ACQ_HITS: u32 = 5;
pub const ACQ_SIGMA_S: f64 = 0.15;
pub const MARGIN_MIN_S: f64 = 0.25;
pub const MARGIN_MAX_S: f64 = 3.0;
pub const LATENCY_MS: u32 = 100;
pub const MAX_433_DUTY: f64 = 0.10;
pub const MIN_1090_DUTY: f64 = 0.90;
pub const SEARCH_MAX_S: f64 = 600.0;
pub const SEARCH_RETRY_S: f64 = 900.0;
pub const VERIFY_EVERY_S: f64 = 21600.0;
pub const VERIFY_AFTER_LOCK_S: f64 = 300.0;
pub const STATE_MAX_AGE_S: f64 = 86400.0;
pub const BURST_MS: u32 = 150;
pub const ACQ_KEEP: usize = 16;
pub const ACQ_REFIT_ROUNDS: usize = 2;
pub const DUP_WINDOW_MAX_S: f64 = 2.0;
pub const FAST_RELOCK_TOL_S: f64 = 0.2;
pub const FAST_RELOCK_MAX_SLOTS: u32 = 4;
pub const KF_SR_MIN: f64 = 0.03;
pub const KF_SM_INIT: f64 = 0.05;
pub const KF_SM_MIN: f64 = 0.02;
pub const KF_SM_MAX: f64 = 0.20;
pub const KF_Q_PHASE: f64 = 0.01;
pub const KF_Q_PERIOD_PPM: f64 = 3e-6;
pub const KF_MARGIN_SIGMAS: f64 = 4.0;
pub const WINDOW_CLOSE_EXTRA_S: f64 = 0.03;
pub const DEADLINE_EXTRA_S: f64 = 0.15;
pub const HIT_RATE_ALPHA: f64 = 0.02;
pub const LOST_PROB: f64 = 1e-6;
pub const N_LOST_MIN: u32 = 16;
pub const N_LOST_MAX: u32 = 40;
pub const BIG_RESID_RUN: u32 = 3;
pub const TENTATIVE_MAX_MISSES: u32 = 6;
pub const VERIFY_DWELL_PERIODS: f64 = 2.2;
pub const MERGE_GAP_EXTRA_S: f64 = 0.2;
pub const STATE_DRIFT_PPM: f64 = 20e-6;
pub const STATE_SAVE_EVERY_S: f64 = 600.0;
pub const MAX_TRACK: usize = 8;

// ---- children ----
pub const CHILD_BACKOFF_MAX_S: f64 = 30.0;
pub const CHILD_MAX_FAILS: u32 = 10;
pub const CHILD_STABLE_S: f64 = 60.0;
/// SIGTERM, then SIGKILL after this long (both children in parallel).
pub const CHILD_STOP_GRACE_S: f64 = 2.0;

// ---- status ----
pub const HTTP_PORT: u16 = 8080;
pub const HTTP_BIND: &str = "127.0.0.1";
pub const HTTP_MAX_CLIENTS: usize = 8;
pub const HTTP_IO_TIMEOUT_S: f64 = 2.0;
pub const MQTT_PORT: u16 = 1883;
pub const STATUS_TOPIC: &str = "sdr_hopper";
pub const DISCOVERY_PREFIX: &str = "homeassistant";
pub const STATE_FILE: &str = "/data/state.json";
pub const STATUS_EVERY_S: f64 = 10.0;
pub const DUTY_WINDOW_S: f64 = 300.0;
/// Seconds without a USB buffer before the radio counts as lost.
pub const STREAM_STALL_S: f64 = 5.0;

// ---- limits ----
pub const MAX_EXTRA_ARGS: usize = 16;
pub const MAX_PROTOCOLS: usize = 32;
pub const MAX_STR: usize = 255;
