/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "scheduler.h"

#include <math.h>
#include <string.h>

const char *sched_mode_name(sched_mode m)
{
    static const char *const names[] = {"search",  "locked",    "verify",
                                        "backoff", "adsb_only", "rtl433_only"};
    return (m >= S_SEARCH && m <= S_FIXED_433) ? names[m] : "?";
}

sched sched_init(const config *c, double now)
{
    sched s;
    memset(&s, 0, sizeof s);
    s.n = c->n_track;
    s.lc = c->learner;
    for (int i = 0; i < s.n; i++) {
        s.trk[i] = trk_init();
        s.tp[i] = trk_params_make(&c->learner, c->learner.latency_ms, c->track[i].burst_ms);
        s.required[i] = c->track[i].required;
        s.last_lock_seen[i] = -INFINITY;
    }
    s.t_switch = DEF_T_SWITCH_S;
    s.override = c->mode;
    s.mode = S_SEARCH;
    s.search_since = now;
    s.next_verify = INFINITY;
    return sched_tick(s, now);
}

sched sched_set_override(sched s, run_mode m, double now)
{
    s.override = m;
    if (m == MODE_AUTO && (s.mode == S_FIXED_1090 || s.mode == S_FIXED_433)) {
        s.mode = S_SEARCH;
        s.search_since = now;
    }
    return sched_tick(s, now);
}

sched sched_set_t_switch(sched s, double t_switch)
{
    s.t_switch = t_switch;
    return s;
}

sched sched_on_event(sched s, int dev, double z)
{
    if (dev < 0 || dev >= s.n)
        return s;
    bool verifying = s.mode == S_VERIFY || s.mode == S_FIXED_433;
    s.trk[dev] = trk_on_event(s.trk[dev], &s.tp[dev], z, verifying);
    return sched_tick(s, z);
}

static bool required_unlocked(const sched *s)
{
    for (int i = 0; i < s->n; i++)
        if (s->required[i] && !trk_is_tracking(&s->trk[i]))
            return true;
    return false;
}

static double max_period(const sched *s)
{
    double p = 0;
    for (int i = 0; i < s->n; i++)
        if (trk_is_tracking(&s->trk[i]))
            p = fmax(p, s->trk[i].P);
    return p;
}

/* Schedule a verification VERIFY_AFTER_LOCK_S after every new lock. */
static sched note_new_locks(sched s)
{
    for (int i = 0; i < s.n; i++) {
        if (s.trk[i].st == TRK_LOCKED && s.trk[i].locked_at > s.last_lock_seen[i]) {
            s.last_lock_seen[i] = s.trk[i].locked_at;
            s.next_verify = fmin(s.next_verify, s.trk[i].locked_at + DEF_VERIFY_AFTER_LOCK_S);
        }
    }
    return s;
}

static sched tick_auto(sched s, double now)
{
    if (s.mode == S_FIXED_1090 || s.mode == S_FIXED_433)
        s.mode = S_SEARCH, s.search_since = now;
    if (required_unlocked(&s)) {
        if (s.mode == S_BACKOFF && now < s.backoff_until)
            return s;
        if (s.mode != S_SEARCH)
            s.mode = S_SEARCH, s.search_since = now;
        if (now - s.search_since >= s.lc.search_max_s) {
            s.mode = S_BACKOFF;
            s.backoff_until = now + s.lc.search_retry_s;
        }
        return s;
    }
    if (s.mode == S_VERIFY && now < s.verify_until)
        return s;
    if (s.lc.verify_every_s > 0 && now >= s.next_verify && max_period(&s) > 0) {
        s.mode = S_VERIFY;
        s.verify_until = now + VERIFY_DWELL_PERIODS * max_period(&s);
        s.next_verify = now + s.lc.verify_every_s;
        return s;
    }
    s.mode = S_LOCKED;
    return s;
}

sched sched_tick(sched s, double now)
{
    for (int i = 0; i < s.n; i++)
        s.trk[i] = trk_on_tick(s.trk[i], &s.tp[i], now);
    s = note_new_locks(s);
    if (s.override == MODE_ADSB_ONLY)
        s.mode = S_FIXED_1090;
    else if (s.override == MODE_RTL433_ONLY)
        s.mode = S_FIXED_433;
    else
        s = tick_auto(s, now);
    return s;
}

static double duty_cap(const learner_cfg *lc)
{
    return fmin(lc->max_433_duty, 1.0 - lc->min_1090_duty);
}

/* Fraction of time on 433 for device i with margin m. */
static double device_duty(const sched *s, int i, double m)
{
    const trk_params *p = &s->tp[i];
    double w = p->burst_s + 2.0 * m + WINDOW_CLOSE_EXTRA_S + 2.0 * s->t_switch;
    return w / s->trk[i].P;
}

void sched_margin_caps(const sched *s, double caps[MAX_TRACK])
{
    double total = 0, cap = duty_cap(&s->lc), nat[MAX_TRACK] = {0};
    for (int i = 0; i < s->n; i++) {
        caps[i] = INFINITY;
        if (!trk_is_tracking(&s->trk[i]))
            continue;
        nat[i] = device_duty(s, i, trk_margin(&s->trk[i], &s->tp[i]));
        total += nat[i];
    }
    if (total <= cap)
        return;
    for (int i = 0; i < s->n; i++) {
        if (!trk_is_tracking(&s->trk[i]))
            continue;
        double allowed = nat[i] * cap / total * s->trk[i].P;
        double m = (allowed - s->tp[i].burst_s - WINDOW_CLOSE_EXTRA_S - 2.0 * s->t_switch) / 2.0;
        caps[i] = fmax(m, 0.0);
    }
}

double sched_planned_duty(const sched *s)
{
    if (s->mode != S_LOCKED)
        return (s->mode == S_SEARCH || s->mode == S_VERIFY || s->mode == S_FIXED_433) ? 1.0 : 0.0;
    double caps[MAX_TRACK], d = 0;
    sched_margin_caps(s, caps);
    for (int i = 0; i < s->n; i++)
        if (trk_is_tracking(&s->trk[i]))
            d += device_duty(s, i, fmin(trk_margin(&s->trk[i], &s->tp[i]), caps[i]));
    return d;
}

/* Earliest radio-on interval [start, end] (start includes t_switch) that ends
 * after now, merging intervals closer than 2*t_switch + MERGE_GAP_EXTRA_S. */
static void next_interval(const sched *s, double now, double *start, double *end)
{
    double caps[MAX_TRACK], st[2 * MAX_TRACK], en[2 * MAX_TRACK];
    int n = 0;
    sched_margin_caps(s, caps);
    for (int i = 0; i < s->n; i++) {
        if (!trk_is_tracking(&s->trk[i]))
            continue;
        for (int k = 0; k < 2; k++) {
            window w = trk_window(&s->trk[i], &s->tp[i], k, caps[i]);
            st[n] = w.open - s->t_switch;
            en[n++] = w.close;
        }
    }
    *start = *end = INFINITY;
    double gap = 2.0 * s->t_switch + MERGE_GAP_EXTRA_S;
    for (int i = 0; i < n; i++)
        if (en[i] > now && st[i] < *start)
            *start = st[i], *end = en[i];
    for (bool grew = true; grew && isfinite(*start);) {
        grew = false;
        for (int i = 0; i < n; i++)
            if (en[i] > *end && st[i] <= *end + gap)
                *end = en[i], grew = true;
    }
}

band_want sched_want(const sched *s, double now)
{
    switch (s->mode) {
    case S_FIXED_1090: return (band_want){BAND_1090, now + 1.0};
    case S_FIXED_433:
    case S_SEARCH: return (band_want){BAND_433, now + 1.0};
    case S_VERIFY: return (band_want){BAND_433, fmin(s->verify_until, now + 1.0)};
    case S_BACKOFF: return (band_want){BAND_1090, fmin(s->backoff_until, now + 1.0)};
    default: break;
    }
    double a, b;
    next_interval(s, now, &a, &b);
    if (now >= a && now < b)
        return (band_want){BAND_433, fmin(b, now + 1.0)};
    return (band_want){BAND_1090, fmin(a, now + 1.0)};
}
