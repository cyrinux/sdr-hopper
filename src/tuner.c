/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "tuner.h"

#include "defaults.h"
#include "log.h"
#include "timeutil.h"

static route route_of(band b)
{
    return b == BAND_433 ? ROUTE_433 : ROUTE_1090;
}

static double buffer_s(void)
{
    return (double)DEF_USB_BUF_BYTES / 2.0 / DEF_SAMPLE_RATE;
}

/* Called without the lock held. Returns the band the radio ended on. */
static band hop(tuner *t, band to)
{
    router_set(t->rt, ROUTE_BLANK, 0);
    double t0 = mono_now();
    int rc = radio_tune(t->r, to);
    double dt = mono_now() - t0;
    band ended = to;
    if (rc != 0) {
        LOGW("retune to %s failed after %.0f ms, returning to 1090", band_name(to), dt * 1e3);
        ended = BAND_1090;
        if (radio_tune(t->r, BAND_1090) != 0)
            LOGE("retune back to 1090 failed too");
    }
    uint64_t from = router_seq(t->rt) + (uint64_t)t->settle_buffers;
    router_set(t->rt, route_of(ended), from);
    pthread_mutex_lock(&t->mu);
    t->retunes++;
    t->retune_errors += rc != 0;
    t->last_call_s = dt;
    if (rc == 0) {
        double sample = dt + t->settle_buffers * buffer_s();
        t->t_switch = (1.0 - T_SWITCH_EMA_ALPHA) * t->t_switch + T_SWITCH_EMA_ALPHA * sample;
    }
    pthread_mutex_unlock(&t->mu);
    return ended;
}

static void *run(void *p)
{
    tuner *t = p;
    pthread_mutex_lock(&t->mu);
    while (!t->stop) {
        if (t->want == t->cur) {
            pthread_cond_wait(&t->cv, &t->mu);
            continue;
        }
        band to = t->want;
        t->busy = true;
        pthread_mutex_unlock(&t->mu);
        band ended = hop(t, to);
        pthread_mutex_lock(&t->mu);
        t->cur = ended;
        if (ended != to)
            t->want = ended; /* the scheduler asks again on its next tick */
        t->busy = false;
    }
    pthread_mutex_unlock(&t->mu);
    return NULL;
}

int tuner_start(tuner *t, radio *r, router *rt, int settle_buffers, band initial)
{
    *t = (tuner){.r = r,
                 .rt = rt,
                 .settle_buffers = settle_buffers,
                 .want = initial,
                 .cur = initial,
                 .t_switch = DEF_T_SWITCH_S};
    router_set(rt, route_of(initial), 0);
    if (pthread_mutex_init(&t->mu, NULL) != 0 || pthread_cond_init(&t->cv, NULL) != 0)
        return -1;
    return pthread_create(&t->thread, NULL, run, t) == 0 ? 0 : -1;
}

void tuner_stop(tuner *t)
{
    pthread_mutex_lock(&t->mu);
    t->stop = true;
    pthread_cond_signal(&t->cv);
    pthread_mutex_unlock(&t->mu);
    pthread_join(t->thread, NULL);
    pthread_cond_destroy(&t->cv);
    pthread_mutex_destroy(&t->mu);
}

void tuner_request(tuner *t, band b)
{
    pthread_mutex_lock(&t->mu);
    if (t->want != b) {
        t->want = b;
        pthread_cond_signal(&t->cv);
    }
    pthread_mutex_unlock(&t->mu);
}

tuner_status tuner_get(tuner *t)
{
    pthread_mutex_lock(&t->mu);
    tuner_status s = {t->cur,         t->want,    t->busy,         t->t_switch,
                      t->last_call_s, t->retunes, t->retune_errors};
    pthread_mutex_unlock(&t->mu);
    return s;
}
