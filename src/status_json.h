/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Status snapshot -> JSON (served on /status and published over MQTT), and
 * the Home Assistant MQTT discovery documents. */
#ifndef SDR_HOPPER_STATUS_JSON_H
#define SDR_HOPPER_STATUS_JSON_H

#include <stdint.h>

#include "config.h"

typedef struct {
    char model[CFG_STR];
    long long id;
    const char *state;
    double period_s; /* 0 when unknown */
    double phase_sigma_ms;
    double margin_ms;
    double next_window_in_s; /* <0 when none */
    unsigned long hits, misses;
    int consecutive_misses;
    double hit_rate;
    double last_decode_age_s; /* <0 when never */
    unsigned long decodes;
} dev_status;

typedef struct {
    const char *mode;
    const char *override;
    double uptime_s;
    double duty_adsb_5m, duty_rtl433_5m;
    const char *band;
    double t_switch_ms, last_call_ms;
    unsigned long retunes, retune_errors;
    uint64_t clock_slips, dropped_1090, dropped_433, buffers, buffers_1090, buffers_433;
    int n;
    dev_status dev[MAX_TRACK];
    int readsb_pid, rtl433_pid;
    unsigned readsb_restarts, rtl433_restarts;
    bool readsb_enabled;
    unsigned long lines, other_events;
} status_snapshot;

/* malloc'd JSON text, caller frees; NULL on allocation failure. */
char *status_to_json(const status_snapshot *s);

/* Discovery: fills topic and payload (malloc'd) for entity k = 0..n-1;
 * returns the number of entities when payload is NULL-checked out of range. */
int discovery_count(int n_devices);
char *discovery_doc(const mqtt_cfg *m, const config *c, int k, char *topic, size_t topic_len);

#endif
