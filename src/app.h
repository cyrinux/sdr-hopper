/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The daemon: wiring of radio, router, tuner, children, scheduler, status. */
#ifndef SDR_HOPPER_APP_H
#define SDR_HOPPER_APP_H

#include <stdbool.h>
#include <stdint.h>

#include "child.h"
#include "config.h"
#include "http.h"
#include "mqtt.h"
#include "radio.h"
#include "ring.h"
#include "router.h"
#include "rtltcp.h"
#include "scheduler.h"
#include "sink.h"
#include "status_json.h"
#include "tuner.h"

#define DUTY_SAMPLES 31 /* 5 min of 10 s samples, plus one */

typedef struct {
    double t;
    router_stats st;
} duty_sample;

typedef struct {
    config cfg;
    radio *radio;
    ring r1090, r433;
    router rt;
    sink s1090, s433;
    rtltcp tcp;
    tuner tun;
    child readsb, rtl433;
    sched sch;
    http_server http;
    mqtt_client *mqtt;
    int sig_fd, timer_fd;
    double started, next_status, next_save, next_http;
    uint64_t last_seq;      /* router buffer count at last_seq_change */
    double last_seq_change; /* mono time the stream last advanced */
    bool radio_started, tuner_started;
    duty_sample duty[DUTY_SAMPLES];
    int duty_n, duty_next;
    double last_decode[MAX_TRACK];
    unsigned long decodes[MAX_TRACK];
    unsigned long lines, other_events;
    line_buf out_lines;
    sched_mode last_mode;
    bool stop;
    int exit_code;
} app;

/* Sets everything up and starts the radio and children. Returns 0 or -1. */
int app_init(app *a, const config *c, const char *radio_spec);
/* Runs until SIGTERM/SIGINT or a fatal error; returns the exit code. */
int app_run(app *a);
void app_teardown(app *a);

/* Child command lines (exposed for tests). */
int app_build_readsb(child *ch, const config *c);
int app_build_rtl433(child *ch, const config *c, int port);

/* Status (app_status.c). */
void app_duty_sample(app *a, double now);
status_snapshot app_snapshot(app *a, double now);
char *app_status_json(void *ctx);
bool app_healthy(void *ctx);
void app_save_state(app *a, bool durable);
/* Seconds since the radio last delivered a buffer (updated by app_healthy). */
double app_stream_idle(app *a, double now);

#endif
