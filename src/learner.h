/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Per-device lattice tracker: acquisition (SEARCH), then a two-state Kalman
 * filter on (next arrival time, period). Pure: time and events are passed in,
 * every update returns a new value. Times are CLOCK_MONOTONIC seconds. */
#ifndef SDR_HOPPER_LEARNER_H
#define SDR_HOPPER_LEARNER_H

#include <stdbool.h>

#include "acquire.h"
#include "config.h"

typedef enum { TRK_SEARCH = 0, TRK_TENTATIVE, TRK_LOCKED } trk_state;

typedef struct {
    learner_cfg lc;
    double latency_s; /* L: burst end to JSON line */
    double burst_s;   /* D: on-air length */
} trk_params;

typedef struct {
    trk_state st;
    double arr[ACQ_KEEP]; /* recent arrivals while searching */
    int n_arr;
    double p_old; /* period kept for fast relock, 0 if none */
    double phi;   /* predicted arrival time of the current slot */
    double P;
    double C[2][2];
    double sm; /* measurement noise estimate */
    double hit_rate;
    unsigned long hits, misses;
    int consec_miss;
    int big_run;
    int tent_misses;
    double last_event; /* -inf when none */
    double locked_at;  /* time of the last lock, -inf when none */
    double last_y;
    int lost_count;
    int verify_fails;
} tracker;

typedef struct {
    double open;     /* radio must be on 433 and settled from here */
    double close;    /* radio may leave from here */
    double deadline; /* last arrival time attributed to this slot */
    double margin;
} window;

trk_params trk_params_make(const learner_cfg *lc, int latency_ms, int burst_ms);
tracker trk_init(void);

/* A matching decode arrived at time z. verifying: the radio is parked on 433
 * for a lattice check, so an off-lattice event means the lattice is wrong. */
tracker trk_on_event(tracker t, const trk_params *p, double z, bool verifying);

/* Close every slot whose deadline passed before now (misses). */
tracker trk_on_tick(tracker t, const trk_params *p, double now);

/* Natural margin of the current slot (before any duty cap). */
double trk_margin(const tracker *t, const trk_params *p);

/* Window of the current slot (k = 0) or the one after (k = 1), with the
 * margin limited to m_cap. */
window trk_window(const tracker *t, const trk_params *p, int k, double m_cap);

/* Consecutive misses that declare the lattice lost at this hit rate. */
int trk_n_lost(double hit_rate);

/* Lock from an acquisition result at time now. */
tracker trk_lock(tracker t, const acq_result *a, double now);

/* Restore from saved state: phi_saved/age are in the same clock as now. */
tracker trk_restore(double P, double phi, const double C[2][2], double sm, double hit_rate,
                    double age, const trk_params *p, double now);

bool trk_is_tracking(const tracker *t);
const char *trk_state_name(trk_state s);

#endif
