/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Hop thread: performs retunes requested by the main loop so the blocking
 * I2C calls never stall event timestamping. Sequence per hop: route BLANK,
 * set gain and frequency (timed), then route the new band from the buffer
 * counter + settle_buffers. */
#ifndef SDR_HOPPER_TUNER_H
#define SDR_HOPPER_TUNER_H

#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>

#include "radio.h"
#include "router.h"

typedef struct {
    radio *r;
    router *rt;
    int settle_buffers;
    pthread_t thread;
    pthread_mutex_t mu;
    pthread_cond_t cv;
    band want;
    band cur;
    bool busy;
    bool stop;
    double t_switch; /* EMA of call + settle, seconds */
    double last_call_s;
    unsigned long retunes;
    unsigned long retune_errors;
} tuner;

/* The radio must already be tuned to `initial` and streaming. */
int tuner_start(tuner *t, radio *r, router *rt, int settle_buffers, band initial);
void tuner_stop(tuner *t);
void tuner_request(tuner *t, band b);

typedef struct {
    band cur;
    band want;
    bool busy;
    double t_switch;
    double last_call_s;
    unsigned long retunes;
    unsigned long retune_errors;
} tuner_status;

tuner_status tuner_get(tuner *t);

#endif
