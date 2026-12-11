/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "learner.h"

#include <math.h>
#include <string.h>

static double clampd(double v, double lo, double hi)
{
    return v < lo ? lo : (v > hi ? hi : v);
}

trk_params trk_params_make(const learner_cfg *lc, int latency_ms, int burst_ms)
{
    return (trk_params){.lc = *lc, .latency_s = latency_ms / 1000.0, .burst_s = burst_ms / 1000.0};
}

tracker trk_init(void)
{
    tracker t;
    memset(&t, 0, sizeof t);
    t.st = TRK_SEARCH;
    t.last_event = -INFINITY;
    t.locked_at = -INFINITY;
    t.sm = KF_SM_INIT;
    return t;
}

bool trk_is_tracking(const tracker *t)
{
    return t->st != TRK_SEARCH;
}

const char *trk_state_name(trk_state s)
{
    static const char *const names[] = {"search", "tentative", "locked"};
    return (s >= TRK_SEARCH && s <= TRK_LOCKED) ? names[s] : "?";
}

int trk_n_lost(double hit_rate)
{
    if (hit_rate <= 0.0)
        return N_LOST_MAX;
    if (hit_rate >= 0.999)
        return N_LOST_MIN;
    int n = (int)ceil(log(LOST_PROB) / log(1.0 - hit_rate));
    return n < N_LOST_MIN ? N_LOST_MIN : (n > N_LOST_MAX ? N_LOST_MAX : n);
}

static tracker to_search(tracker t, double p_old)
{
    t.st = TRK_SEARCH;
    t.p_old = p_old;
    t.n_arr = 0;
    t.consec_miss = t.big_run = t.tent_misses = 0;
    return t;
}

static tracker predict(tracker t);

tracker trk_lock(tracker t, const acq_result *a, double now)
{
    double sr = fmax(a->sigma, KF_SR_MIN);
    int span = a->span > 0 ? a->span : 1;
    t.st = TRK_LOCKED;
    t.P = a->period;
    t.phi = a->phi;
    t.C[0][0] = sr * sr;
    t.C[0][1] = t.C[1][0] = 0.0;
    t.C[1][1] = (2.0 * sr / span) * (2.0 * sr / span);
    t.sm = KF_SM_INIT;
    t.hit_rate = clampd((double)a->n / (span + 1), 0.05, 1.0);
    t.consec_miss = t.big_run = t.tent_misses = 0;
    t.n_arr = 0;
    t.locked_at = now;
    while (t.phi <= now)
        t = predict(t);
    return t;
}

/* Advance to the next slot: phi += P and C = F C F' + Q. */
static tracker predict(tracker t)
{
    double c00 = t.C[0][0], c01 = t.C[0][1], c11 = t.C[1][1];
    double qp = KF_Q_PERIOD_PPM * t.P;
    t.phi += t.P;
    t.C[0][0] = c00 + 2.0 * c01 + c11 + KF_Q_PHASE * KF_Q_PHASE;
    t.C[0][1] = t.C[1][0] = c01 + c11;
    t.C[1][1] = c11 + qp * qp;
    return t;
}

static tracker kalman_hit(tracker t, double y)
{
    double s = t.C[0][0] + t.sm * t.sm;
    double k0 = t.C[0][0] / s, k1 = t.C[1][0] / s;
    double c00 = t.C[0][0], c01 = t.C[0][1], c11 = t.C[1][1];
    t.phi += k0 * y;
    t.P += k1 * y;
    t.C[0][0] = (1.0 - k0) * c00;
    t.C[0][1] = t.C[1][0] = (1.0 - k0) * c01;
    t.C[1][1] = c11 - k1 * c01;
    t.sm = clampd(0.9 * t.sm + 0.1 * 1.25 * fabs(y), KF_SM_MIN, KF_SM_MAX);
    t.hits++;
    t.consec_miss = 0;
    t.hit_rate = (1.0 - HIT_RATE_ALPHA) * t.hit_rate + HIT_RATE_ALPHA;
    t.last_y = y;
    return predict(t);
}

double trk_margin(const tracker *t, const trk_params *p)
{
    double m = KF_MARGIN_SIGMAS * sqrt(t->C[0][0] + t->sm * t->sm);
    return clampd(m, p->lc.margin_min_s, p->lc.margin_max_s);
}

window trk_window(const tracker *t, const trk_params *p, int k, double m_cap)
{
    double m = fmin(trk_margin(t, p), m_cap);
    double phi = t->phi + k * t->P;
    window w;
    w.margin = m;
    w.open = phi - p->latency_s - p->burst_s - m;
    w.close = phi - p->latency_s + m + WINDOW_CLOSE_EXTRA_S;
    w.deadline = w.close + p->latency_s + DEADLINE_EXTRA_S;
    return w;
}

static tracker on_miss(tracker t)
{
    t.misses++;
    t.consec_miss++;
    t.tent_misses++;
    t.hit_rate *= 1.0 - HIT_RATE_ALPHA;
    return predict(t);
}

tracker trk_on_tick(tracker t, const trk_params *p, double now)
{
    while (trk_is_tracking(&t)) {
        window w = trk_window(&t, p, 0, INFINITY);
        if (now <= w.deadline)
            break;
        t = on_miss(t);
        bool lost = t.st == TRK_TENTATIVE ? t.tent_misses >= TENTATIVE_MAX_MISSES
                                          : t.consec_miss >= trk_n_lost(t.hit_rate);
        if (lost) {
            t.lost_count++;
            t = to_search(t, t.P);
        }
    }
    return t;
}

static tracker search_event(tracker t, const trk_params *p, double z)
{
    if (t.n_arr == ACQ_KEEP) {
        memmove(t.arr, t.arr + 1, (ACQ_KEEP - 1) * sizeof t.arr[0]);
        t.n_arr--;
    }
    t.arr[t.n_arr++] = z;
    acq_result a;
    if (acq_fast_relock(t.arr, t.n_arr, t.p_old, &a))
        return trk_lock(t, &a, z);
    if (t.n_arr >= p->lc.acq_hits && acq_fit(t.arr, t.n_arr, &p->lc, &a))
        return trk_lock(t, &a, z);
    return t;
}

static tracker tracking_event(tracker t, const trk_params *p, double z, bool verifying)
{
    double m = trk_margin(&t, p);
    double y = z - t.phi;
    if (fabs(y) <= m + DEADLINE_EXTRA_S) {
        t.big_run = fabs(y) > m ? t.big_run + 1 : 0;
        if (t.st == TRK_TENTATIVE)
            t.st = TRK_LOCKED;
        t = kalman_hit(t, y);
        if (t.big_run >= BIG_RESID_RUN) {
            t.lost_count++;
            t = to_search(t, t.P);
        }
        return t;
    }
    double yk = y - t.P * round(y / t.P);
    if (verifying && fabs(yk) > m) {
        /* Off-lattice decode while parked on 433: the lattice is wrong. */
        t.verify_fails++;
        t = to_search(t, 0.0);
        t.arr[t.n_arr++] = z;
    }
    return t;
}

tracker trk_on_event(tracker t, const trk_params *p, double z, bool verifying)
{
    double dup = fmin(DUP_WINDOW_MAX_S, p->lc.period_min_s / 2.0);
    if (z - t.last_event < dup)
        return t;
    t.last_event = z;
    t = trk_on_tick(t, p, z);
    return trk_is_tracking(&t) ? tracking_event(t, p, z, verifying) : search_event(t, p, z);
}

tracker trk_restore(double P, double phi, const double C[2][2], double sm, double hit_rate,
                    double age, const trk_params *p, double now)
{
    tracker t = trk_init();
    if (!(P >= p->lc.period_min_s && P <= p->lc.period_max_s) || !(age >= 0))
        return t;
    if (age > p->lc.state_max_age_s)
        return to_search(t, P);
    double drift = STATE_DRIFT_PPM * age;
    t.P = P;
    t.phi = phi;
    memcpy(t.C, C, sizeof t.C);
    t.C[0][0] += drift * drift;
    t.sm = clampd(sm, KF_SM_MIN, KF_SM_MAX);
    t.hit_rate = clampd(hit_rate, 0.05, 1.0);
    if (now >= t.phi)
        t.phi += (floor((now - t.phi) / P) + 1.0) * P;
    if (KF_MARGIN_SIGMAS * sqrt(t.C[0][0]) > p->lc.margin_max_s)
        return to_search(t, P);
    t.st = TRK_TENTATIVE;
    t.locked_at = now;
    return t;
}
