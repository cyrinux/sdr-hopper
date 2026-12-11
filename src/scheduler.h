/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Scheduler: global mode (search, locked, verify, backoff, fixed), the union
 * of the devices' windows under the duty cap, and the band the radio should
 * be on at any time. Pure: no I/O, time passed in. */
#ifndef SDR_HOPPER_SCHEDULER_H
#define SDR_HOPPER_SCHEDULER_H

#include <stdbool.h>

#include "config.h"
#include "learner.h"
#include "radio.h"

typedef enum {
    S_SEARCH = 0, /* parked on 433 until every required device locks */
    S_LOCKED,     /* hop around predicted windows */
    S_VERIFY,     /* parked on 433 to check the lattice */
    S_BACKOFF,    /* search gave up for a while: 1090 only */
    S_FIXED_1090, /* override adsb_only */
    S_FIXED_433,  /* override rtl433_only */
} sched_mode;

typedef struct {
    int n;
    tracker trk[MAX_TRACK];
    trk_params tp[MAX_TRACK];
    bool required[MAX_TRACK];
    learner_cfg lc;
    double t_switch;
    run_mode override;
    sched_mode mode;
    double search_since;
    double backoff_until;
    double verify_until;
    double next_verify;
    double last_lock_seen[MAX_TRACK];
} sched;

typedef struct {
    band b;
    double until; /* re-evaluate no later than this */
} band_want;

sched sched_init(const config *c, double now);
sched sched_set_override(sched s, run_mode m, double now);
sched sched_set_t_switch(sched s, double t_switch);
sched sched_on_event(sched s, int dev, double z);
sched sched_tick(sched s, double now);
band_want sched_want(const sched *s, double now);

/* Margin cap per device so that the union respects the duty limits. */
void sched_margin_caps(const sched *s, double caps[MAX_TRACK]);
/* Expected 433 duty of the current windows (0 when not hopping). */
double sched_planned_duty(const sched *s);

const char *sched_mode_name(sched_mode m);

#endif
