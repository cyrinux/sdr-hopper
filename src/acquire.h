/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Acquisition: find the transmission lattice (period, phase) from a handful of
 * arrival times that may have gaps (missed slots). Pure functions. */
#ifndef SDR_HOPPER_ACQUIRE_H
#define SDR_HOPPER_ACQUIRE_H

#include <stdbool.h>

#include "config.h"

typedef struct {
    double period;
    double phi;   /* fitted arrival time of the last arrival's slot */
    double sigma; /* RMS residual */
    int span;     /* slots between first and last arrival */
    int n;        /* arrivals used */
} acq_result;

/* Least-squares lattice fit. t: ascending arrival times, n >= 2.
 * Tries P = d_min / k for k = 1, 2, ... and keeps the largest period that
 * fits every arrival within acq_sigma (RMS) and 3*acq_sigma (max). */
bool acq_fit(const double *t, int n, const learner_cfg *cfg, acq_result *out);

/* Fast relock with a known period: true when the last two arrivals are
 * 1..FAST_RELOCK_MAX_SLOTS periods apart within FAST_RELOCK_TOL_S. */
bool acq_fast_relock(const double *t, int n, double p_old, acq_result *out);

#endif
