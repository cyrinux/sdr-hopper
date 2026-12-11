/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Every default value and fixed constant of sdr-hopper lives here. */
#ifndef SDR_HOPPER_DEFAULTS_H
#define SDR_HOPPER_DEFAULTS_H

#define SDRH_VERSION "0.1.0"

/* ---- radio ---- */
#define DEF_SAMPLE_RATE 2400000u
#define DEF_USB_BUFFERS 15
#define DEF_USB_BUF_BYTES 32768u /* 16384 IQ samples, 6.83 ms */
#define DEF_DEVICE 0
#define DEF_PPM 0
#define DEF_FREQ_1090 1090000000u
#define DEF_FREQ_433 433920000u
#define DEF_GAIN_1090 GAIN_MAX
#define DEF_GAIN_433 GAIN_AUTO
#define DEF_BIAS_TEE 0
#define DEF_SETTLE_BUFFERS 2
#define DEF_CLOCK_SLIP_MS 250
#define DEF_T_SWITCH_S 0.100 /* initial estimate of call + settle (M1: 60-90 ms call) */
#define T_SWITCH_EMA_ALPHA 0.2
#define RETUNE_RETRIES 1

/* ---- readsb ---- */
#define DEF_READSB_PATH "readsb"
#define DEF_READSB_JSON_DIR "/run/readsb"
#define DEF_BEAST_PORT 30005
#define READSB_RING_BYTES (8u << 20)
#define READSB_PIPE_BYTES (1 << 20)
#define PAD_VALUE 127

/* ---- rtl_433 ---- */
#define DEF_RTL433_PATH "rtl_433"
#define DEF_RTL433_CONVERT "si"
#define DEF_DIGITAL_GAIN 3.0
#define RTL433_RING_BYTES (1u << 20)
#define RTL433_BLOCK_BYTES 32768
#define RTL433_RATE_ARG "240k"
#define RTLTCP_TUNER_R820T 5u
#define RTLTCP_GAIN_COUNT 29u
#define RTLTCP_CMD_BYTES 5

/* ---- decimator / filler ---- */
#define DECIM_FACTOR 10
#define FIR_TAPS 145
#define FIR_KAISER_BETA 5.65
#define FIR_CUTOFF_HZ 120000.0
#define FILLER_INITIAL_RMS 4.0
#define FILLER_WINDOWS 8
#define FILLER_MIN_RMS 0.5

/* ---- learner ---- */
#define DEF_PERIOD_MIN_S 8.0
#define DEF_PERIOD_MAX_S 300.0
#define DEF_ACQ_HITS 5
#define DEF_ACQ_SIGMA_S 0.15
#define DEF_MARGIN_MIN_S 0.25
#define DEF_MARGIN_MAX_S 3.0
#define DEF_LATENCY_MS 100
#define DEF_MAX_433_DUTY 0.10
#define DEF_MIN_1090_DUTY 0.90
#define DEF_SEARCH_MAX_S 600.0
#define DEF_SEARCH_RETRY_S 900.0
#define DEF_VERIFY_EVERY_S 21600.0
#define DEF_VERIFY_AFTER_LOCK_S 300.0
#define DEF_STATE_MAX_AGE_S 86400.0
#define DEF_BURST_MS 150
#define ACQ_KEEP 16
#define ACQ_REFIT_ROUNDS 2
#define DUP_WINDOW_MAX_S 2.0
#define FAST_RELOCK_TOL_S 0.2
#define FAST_RELOCK_MAX_SLOTS 4
#define KF_SR_MIN 0.03
#define KF_SM_INIT 0.05
#define KF_SM_MIN 0.02
#define KF_SM_MAX 0.20
#define KF_Q_PHASE 0.01
#define KF_Q_PERIOD_PPM 3e-6
#define KF_MARGIN_SIGMAS 4.0
#define WINDOW_CLOSE_EXTRA_S 0.03
#define DEADLINE_EXTRA_S 0.15
#define HIT_RATE_ALPHA 0.02
#define LOST_PROB 1e-6
#define N_LOST_MIN 16
#define N_LOST_MAX 40
#define BIG_RESID_RUN 3
#define TENTATIVE_MAX_MISSES 6
#define VERIFY_DWELL_PERIODS 2.2
#define MERGE_GAP_EXTRA_S 0.2
#define STATE_DRIFT_PPM 20e-6
#define STATE_SAVE_EVERY_S 600.0
#define MAX_TRACK 8

/* ---- children ---- */
#define CHILD_BACKOFF_MAX_S 30
#define CHILD_MAX_FAILS 10
#define CHILD_STABLE_S 60.0
#define CHILD_STOP_GRACE_S 2.0

/* ---- status ---- */
#define DEF_HTTP_PORT 8080
#define DEF_MQTT_PORT 1883
#define DEF_STATUS_TOPIC "sdr_hopper"
#define DEF_DISCOVERY_PREFIX "homeassistant"
#define DEF_STATE_FILE "/data/state.json"
#define STATUS_EVERY_S 10.0
#define DUTY_WINDOW_S 300.0

/* ---- string limits ---- */
#define CFG_STR 128
#define DEF_HTTP_BIND "127.0.0.1"
#define CFG_PATH 256
#define CFG_MAX_EXTRA 16
#define CFG_MAX_PROTOCOLS 32

#endif
