/* SPDX-License-Identifier: GPL-3.0-or-later */
/* JSON configuration -> validated, immutable struct. */
#ifndef SDR_HOPPER_CONFIG_H
#define SDR_HOPPER_CONFIG_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "defaults.h"

/* Gain values are tenths of dB, or one of these markers. */
#define GAIN_AUTO (-1)
#define GAIN_MAX (-2)

typedef enum { MODE_AUTO = 0, MODE_ADSB_ONLY, MODE_RTL433_ONLY } run_mode;
typedef enum { FILLER_NOISE = 0, FILLER_SILENCE } filler_kind;

typedef struct {
    int device;
    int ppm;
    int gain_1090; /* tenths of dB, GAIN_AUTO or GAIN_MAX */
    int gain_433;
    uint32_t freq_1090;
    uint32_t freq_433;
    bool bias_tee;
    int settle_buffers;
    int clock_slip_ms;
} radio_cfg;

typedef struct {
    bool enabled;
    char path[CFG_PATH];
    char json_dir[CFG_PATH];
    int beast_port;
    bool has_position;
    double lat;
    double lon;
    int n_extra;
    char extra_args[CFG_MAX_EXTRA][CFG_STR];
} readsb_cfg;

typedef struct {
    char path[CFG_PATH];
    int n_protocols;
    int protocols[CFG_MAX_PROTOCOLS];
    char convert[16];
    double digital_gain;
    filler_kind filler;
    char mqtt_base[CFG_STR];
    int n_extra;
    char extra_args[CFG_MAX_EXTRA][CFG_STR];
} rtl433_cfg;

typedef struct {
    char host[CFG_STR];
    int port;
    char username[CFG_STR];
    char password[CFG_STR];
    char status_topic[CFG_STR];
    bool discovery;
    char discovery_prefix[CFG_STR];
} mqtt_cfg;

typedef struct {
    char model[CFG_STR];
    long long id;
    bool has_channel;
    int channel;
    int burst_ms;
    bool required;
} track_cfg;

typedef struct {
    double period_min_s;
    double period_max_s;
    int acq_hits;
    double acq_sigma_s;
    double margin_min_s;
    double margin_max_s;
    int latency_ms;
    double max_433_duty;
    double min_1090_duty;
    double search_max_s;
    double search_retry_s;
    double verify_every_s;
    double state_max_age_s;
} learner_cfg;

typedef struct {
    radio_cfg radio;
    readsb_cfg readsb;
    rtl433_cfg rtl433;
    mqtt_cfg mqtt;
    int n_track;
    track_cfg track[MAX_TRACK];
    learner_cfg learner;
    int http_port;           /* 0 disables */
    char http_bind[64];      /* IP address; default loopback */
    char http_cors[CFG_STR]; /* Access-Control-Allow-Origin value, empty = none */
    char state_file[CFG_PATH];
    run_mode mode;
    int log_level;
} config;

/* Fills every field with its default (no tracked device, default protocols). */
void config_defaults(config *out);
/* Defaults of one track[] entry (any id, required). */
void config_default_track(track_cfg *t);

/* Parses JSON text over the defaults. Returns 0, or -1 with a message in err. */
int config_parse(const char *json, config *out, char *err, size_t errlen);

/* Reads and parses a file. Same contract as config_parse. */
int config_load(const char *path, config *out, char *err, size_t errlen);

const char *run_mode_name(run_mode m);
int run_mode_parse(const char *s); /* -1 when unknown */

#endif
