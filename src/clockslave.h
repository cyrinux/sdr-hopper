/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Keeps readsb's sample-count clock on the wall clock. readsb timestamps every
 * buffer from the number of samples it has read, so the stream we write must
 * stay in step with real time: when the dongle crystal drifts the error grows,
 * and once it exceeds the slip limit we insert or drop whole padding buffers. */
#ifndef SDR_HOPPER_CLOCKSLAVE_H
#define SDR_HOPPER_CLOCKSLAVE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    double rate;   /* samples per second */
    double slip_s; /* correction threshold */
    double t0;     /* wall (monotonic) time of sample 0, NAN until reset */
    uint64_t written;
    bool correcting;
    uint64_t slips;
} clockslave;

typedef struct {
    size_t pad_before; /* padding samples to emit before this buffer */
    bool skip;         /* drop this buffer */
} cs_action;

void clockslave_init(clockslave *c, double rate, double slip_s);

/* Restart the count: sample 0 corresponds to time t0. */
void clockslave_reset(clockslave *c, double t0);

/* Seconds the written stream is ahead (+) or behind (-) of real time. */
double clockslave_error(const clockslave *c, double now);

/* Decide what to do with the next buffer of n samples ending at time now.
 * may_adjust: the buffer is padding, or hopping is disabled, so dropping it or
 * inserting padding before it is acceptable. */
cs_action clockslave_step(clockslave *c, double now, size_t n, bool may_adjust);

/* Account for samples actually delivered (call after a successful write). */
void clockslave_commit(clockslave *c, size_t n);

#endif
