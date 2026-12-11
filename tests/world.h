/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Event-driven simulation of the radio, the sensors and rtl_433 around the
 * scheduler: used by the scheduler/learner scenario tests (PLAN 5.1). */
#ifndef SDR_HOPPER_WORLD_H
#define SDR_HOPPER_WORLD_H

#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#include "scheduler.h"

typedef struct {
    double P, phase, jitter, miss, d_true;
    double drift_ppm, wander_ppm_h;
    double jump_at, jump_s;
    double change_at, P2;
    double even_only_until;  /* only even slots decode before this time */
    long miss_from, miss_to; /* forced misses for slots in [from, to) */
    bool dead;
    /* runtime */
    double lattice;
    long slot;
    double tx_start, tx_end;
    bool jumped;
} w_stream;

typedef struct {
    int n;
    w_stream st[MAX_TRACK];
    sched s;
    double now, t_switch_true, latency;
    int target;  /* band the radio is switching to / on */
    int settled; /* -1 while switching */
    double settled_since, switch_done;
    double arr_z[64];
    int arr_dev[64];
    int n_arr;
    uint64_t rng;
    /* accounting */
    double t_1090, t_433, t_switching, acct_from;
    long decoded[MAX_TRACK], sent[MAX_TRACK];
    double max_margin_after;
    double margin_from;
    double max_margin;
} world;

static inline double w_unif(world *w)
{
    w->rng ^= w->rng << 13;
    w->rng ^= w->rng >> 7;
    w->rng ^= w->rng << 17;
    return (double)(w->rng >> 11) / 9007199254740992.0;
}

static inline double w_gauss(world *w)
{
    double u = w_unif(w) + 1e-12, v = w_unif(w);
    return sqrt(-2.0 * log(u)) * cos(2.0 * M_PI * v);
}

static inline double w_period(const w_stream *x, double t)
{
    double P = (x->change_at > 0 && t >= x->change_at) ? x->P2 : x->P;
    double ppm = x->drift_ppm + x->wander_ppm_h * t / 3600.0;
    return P * (1.0 + ppm * 1e-6);
}

static inline void w_next_tx(world *w, int i)
{
    w_stream *x = &w->st[i];
    x->slot++;
    x->lattice += w_period(x, x->lattice);
    if (x->jump_at > 0 && !x->jumped && x->lattice >= x->jump_at) {
        x->lattice += x->jump_s;
        x->jumped = true;
    }
    x->tx_start = x->lattice + x->jitter * w_gauss(w);
    x->tx_end = x->tx_start + x->d_true;
}

static inline void w_init(world *w, const config *c, uint64_t seed)
{
    memset(w, 0, sizeof *w);
    w->n = c->n_track;
    w->s = sched_set_t_switch(sched_init(c, 0.0), 0.1);
    w->t_switch_true = 0.1;
    w->latency = c->learner.latency_ms / 1000.0;
    w->target = w->settled = BAND_433;
    w->rng = seed * 0x9E3779B97F4A7C15ull + 1;
    w->margin_from = INFINITY;
}

static inline void w_start_streams(world *w)
{
    for (int i = 0; i < w->n; i++) {
        w->st[i].lattice = w->st[i].phase - w->st[i].P;
        w->st[i].slot = -1;
        w_next_tx(w, i);
    }
}

static inline bool w_decodes(world *w, int i)
{
    w_stream *x = &w->st[i];
    if (x->dead || w->settled != BAND_433 || w->settled_since > x->tx_start)
        return false;
    if (x->tx_start < x->even_only_until && (x->slot % 2) != 0)
        return false;
    if (x->slot >= x->miss_from && x->slot < x->miss_to)
        return false;
    return w_unif(w) >= x->miss;
}

static inline double w_next_time(world *w, double until)
{
    double t = fmin(until, w->now + 1.0);
    if (w->settled < 0)
        t = fmin(t, w->switch_done);
    for (int i = 0; i < w->n; i++)
        t = fmin(t, w->st[i].tx_end);
    for (int k = 0; k < w->n_arr; k++)
        t = fmin(t, w->arr_z[k]);
    return t > w->now ? t : w->now + 1e-6;
}

static inline void w_account(world *w, double dt)
{
    if (w->now < w->acct_from)
        return;
    if (w->settled == BAND_1090)
        w->t_1090 += dt;
    else if (w->settled == BAND_433)
        w->t_433 += dt;
    else
        w->t_switching += dt;
}

static inline void w_deliver(world *w)
{
    for (int k = 0; k < w->n_arr;) {
        if (w->arr_z[k] > w->now) {
            k++;
            continue;
        }
        w->s = sched_on_event(w->s, w->arr_dev[k], w->arr_z[k]);
        w->arr_z[k] = w->arr_z[w->n_arr - 1];
        w->arr_dev[k] = w->arr_dev[--w->n_arr];
    }
}

static inline void w_transmissions(world *w)
{
    for (int i = 0; i < w->n; i++) {
        w_stream *x = &w->st[i];
        if (x->tx_end > w->now)
            continue;
        w->sent[i]++;
        if (w_decodes(w, i) && w->n_arr < 64) {
            w->decoded[i]++;
            w->arr_z[w->n_arr] = x->tx_end + w->latency + 0.01 * w_gauss(w);
            w->arr_dev[w->n_arr++] = i;
        }
        w_next_tx(w, i);
    }
}

static inline void w_track_margin(world *w)
{
    if (w->now < w->margin_from || w->s.mode != S_LOCKED)
        return;
    for (int i = 0; i < w->n; i++)
        if (trk_is_tracking(&w->s.trk[i]))
            w->max_margin = fmax(w->max_margin, trk_margin(&w->s.trk[i], &w->s.tp[i]));
}

/* Runs until time end. */
static inline void w_run(world *w, double end)
{
    while (w->now < end) {
        band_want bw = sched_want(&w->s, w->now);
        if ((int)bw.b != w->target) {
            w->target = (int)bw.b;
            w->settled = -1;
            w->switch_done = w->now + w->t_switch_true;
        }
        double next = fmin(w_next_time(w, bw.until), end);
        w_account(w, next - w->now);
        w->now = next;
        if (w->settled < 0 && w->now >= w->switch_done) {
            w->settled = w->target;
            w->settled_since = w->now;
        }
        w_transmissions(w);
        w_deliver(w);
        w->s = sched_tick(w->s, w->now);
        w_track_margin(w);
    }
}

static inline double w_duty_1090(const world *w)
{
    double tot = w->t_1090 + w->t_433 + w->t_switching;
    return tot > 0 ? w->t_1090 / tot : 0;
}

#endif
