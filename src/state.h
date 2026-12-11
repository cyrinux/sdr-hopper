/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Learner persistence: /data/state.json, written atomically. Phases are
 * stored as Unix time so a restart can resume tracking. */
#ifndef SDR_HOPPER_STATE_H
#define SDR_HOPPER_STATE_H

#include <stdbool.h>
#include <stddef.h>

#include "config.h"
#include "scheduler.h"

typedef struct {
    char model[CFG_STR];
    long long id;
    bool has_channel;
    int channel;
    bool tracking; /* false: only the period is known (fast relock) */
    double P;
    double phi_unix;
    double C[2][2];
    double sm;
    double hit_rate;
} saved_dev;

typedef struct {
    double saved_unix;
    int n;
    saved_dev dev[MAX_TRACK];
} saved_state;

saved_state state_capture(const sched *s, const config *c, double mono, double wall);
sched state_apply(sched s, const saved_state *st, const config *c, double mono, double wall);

/* JSON text (malloc'd, caller frees) or NULL. */
char *state_encode(const saved_state *st);
int state_decode(const char *json, saved_state *out);

/* Atomic replace; fsync only when durable (shutdown), never in the loop. */
int state_save(const char *path, const saved_state *st, bool durable);
int state_load(const char *path, saved_state *out);

#endif
