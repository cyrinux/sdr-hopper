/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "acquire.h"

#include <math.h>

typedef struct {
    double a, b;     /* t = a + b * n */
    double rms, max; /* residuals */
    bool ok;
} line_fit;

/* Fits t_i = a + b * n_i with n_i = round((t_i - t_0) / P). */
static line_fit fit_once(const double *t, int n, double P)
{
    double sn = 0, st = 0, snn = 0, snt = 0;
    long prev = -1;
    line_fit f = {0};
    for (int i = 0; i < n; i++) {
        long k = lround((t[i] - t[0]) / P);
        if (k <= prev && i > 0)
            return f; /* two arrivals in one slot */
        prev = k;
        sn += (double)k;
        st += t[i];
        snn += (double)k * (double)k;
        snt += (double)k * t[i];
    }
    double den = n * snn - sn * sn;
    if (den <= 0)
        return f;
    f.b = (n * snt - sn * st) / den;
    f.a = (st - f.b * sn) / n;
    double ss = 0;
    for (int i = 0; i < n; i++) {
        double r = t[i] - (f.a + f.b * (double)lround((t[i] - t[0]) / P));
        ss += r * r;
        f.max = fmax(f.max, fabs(r));
    }
    f.rms = sqrt(ss / n);
    f.ok = true;
    return f;
}

static bool try_period(const double *t, int n, double P, const learner_cfg *c, acq_result *out)
{
    line_fit f = {0};
    for (int r = 0; r < ACQ_REFIT_ROUNDS; r++) {
        f = fit_once(t, n, P);
        if (!f.ok || f.b <= 0)
            return false;
        P = f.b;
    }
    if (f.rms > c->acq_sigma_s || f.max > 3.0 * c->acq_sigma_s || P < c->period_min_s ||
        P > c->period_max_s)
        return false;
    long last = lround((t[n - 1] - t[0]) / P);
    *out = (acq_result){
        .period = P, .phi = f.a + f.b * (double)last, .sigma = f.rms, .span = (int)last, .n = n};
    return true;
}

bool acq_fit(const double *t, int n, const learner_cfg *c, acq_result *out)
{
    if (n < 2)
        return false;
    double d_min = INFINITY;
    for (int i = 1; i < n; i++)
        d_min = fmin(d_min, t[i] - t[i - 1]);
    if (!(d_min > 0))
        return false;
    int kmax = (int)floor(d_min / c->period_min_s);
    for (int k = 1; k <= kmax; k++)
        if (try_period(t, n, d_min / k, c, out))
            return true;
    return false;
}

bool acq_fast_relock(const double *t, int n, double p_old, acq_result *out)
{
    if (n < 2 || !(p_old > 0))
        return false;
    double d = t[n - 1] - t[n - 2];
    long k = lround(d / p_old);
    if (k < 1 || k > FAST_RELOCK_MAX_SLOTS || fabs(d - (double)k * p_old) > FAST_RELOCK_TOL_S)
        return false;
    *out = (acq_result){.period = p_old,
                        .phi = t[n - 1],
                        .sigma = fabs(d - (double)k * p_old),
                        .span = (int)k,
                        .n = 2};
    return true;
}
