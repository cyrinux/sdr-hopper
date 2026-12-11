/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <math.h>
#include <stdio.h>
#include <string.h>

#include "app.h"
#include "log.h"
#include "state.h"
#include "timeutil.h"

#define HEALTH_STALL_S 5.0

void app_duty_sample(app *a, double now)
{
    a->duty[a->duty_next] = (duty_sample){now, router_stats_get(&a->rt)};
    a->duty_next = (a->duty_next + 1) % DUTY_SAMPLES;
    if (a->duty_n < DUTY_SAMPLES)
        a->duty_n++;
}

/* Fractions of buffers routed to 1090 and 433 over the sampled window. */
static void duty(const app *a, double *d1090, double *d433)
{
    *d1090 = *d433 = 0;
    if (a->duty_n < 2)
        return;
    int newest = (a->duty_next + DUTY_SAMPLES - 1) % DUTY_SAMPLES;
    int oldest = a->duty_n < DUTY_SAMPLES ? 0 : a->duty_next;
    const router_stats *n = &a->duty[newest].st, *o = &a->duty[oldest].st;
    double total = (double)(n->buffers - o->buffers);
    if (total <= 0)
        return;
    *d1090 = (double)(n->buf_1090 - o->buf_1090) / total;
    *d433 = (double)(n->buf_433 - o->buf_433) / total;
}

static dev_status device_status(const app *a, int i, double now)
{
    const tracker *t = &a->sch.trk[i];
    const trk_params *p = &a->sch.tp[i];
    dev_status d;
    memset(&d, 0, sizeof d);
    snprintf(d.model, sizeof d.model, "%s", a->cfg.track[i].model);
    d.id = a->cfg.track[i].id;
    d.state = trk_state_name(t->st);
    bool tracking = trk_is_tracking(t);
    d.period_s = tracking ? t->P : t->p_old;
    d.phase_sigma_ms = tracking ? sqrt(t->C[0][0]) * 1e3 : 0;
    d.margin_ms = tracking ? trk_margin(t, p) * 1e3 : 0;
    d.next_window_in_s = -1;
    if (tracking) {
        window w = trk_window(t, p, 0, INFINITY);
        if (w.open < now)
            w = trk_window(t, p, 1, INFINITY);
        d.next_window_in_s = w.open - now;
    }
    d.hits = t->hits;
    d.misses = t->misses;
    d.consecutive_misses = t->consec_miss;
    d.hit_rate = t->hit_rate;
    d.decodes = a->decodes[i];
    d.last_decode_age_s = a->last_decode[i] >= 0 ? now - a->last_decode[i] : -1;
    return d;
}

status_snapshot app_snapshot(app *a, double now)
{
    status_snapshot s;
    memset(&s, 0, sizeof s);
    s.mode = sched_mode_name(a->sch.mode);
    s.override = run_mode_name(a->sch.override);
    s.uptime_s = now - a->started;
    duty(a, &s.duty_adsb_5m, &s.duty_rtl433_5m);
    tuner_status ts = tuner_get(&a->tun);
    s.band = band_name(ts.cur);
    s.t_switch_ms = ts.t_switch * 1e3;
    s.last_call_ms = ts.last_call_s * 1e3;
    s.retunes = ts.retunes;
    s.retune_errors = ts.retune_errors;
    router_stats rs = router_stats_get(&a->rt);
    s.clock_slips = rs.clock_slips;
    s.dropped_1090 = rs.dropped_1090;
    s.dropped_433 = rs.dropped_433;
    s.buffers = rs.buffers;
    s.buffers_1090 = rs.buf_1090;
    s.buffers_433 = rs.buf_433;
    s.n = a->sch.n;
    for (int i = 0; i < s.n; i++)
        s.dev[i] = device_status(a, i, now);
    s.readsb_enabled = a->cfg.readsb.enabled;
    s.readsb_pid = (int)a->readsb.pid;
    s.rtl433_pid = (int)a->rtl433.pid;
    s.readsb_restarts = a->readsb.restarts;
    s.rtl433_restarts = a->rtl433.restarts;
    s.lines = a->lines;
    s.other_events = a->other_events;
    return s;
}

char *app_status_json(void *ctx)
{
    app *a = ctx;
    status_snapshot s = app_snapshot(a, mono_now());
    return status_to_json(&s);
}

double app_stream_idle(app *a, double now)
{
    uint64_t seq = router_seq(&a->rt);
    if (seq != a->last_seq || a->last_seq_change == 0) {
        a->last_seq = seq;
        a->last_seq_change = now;
    }
    return now - a->last_seq_change;
}

bool app_healthy(void *ctx)
{
    app *a = ctx;
    bool streaming = app_stream_idle(a, mono_now()) < HEALTH_STALL_S;
    bool children = a->rtl433.pid > 0 && (!a->cfg.readsb.enabled || a->readsb.pid > 0);
    return streaming && children;
}

void app_save_state(app *a, bool durable)
{
    if (!a->cfg.state_file[0])
        return;
    saved_state st = state_capture(&a->sch, &a->cfg, mono_now(), wall_now());
    if (state_save(a->cfg.state_file, &st, durable) == 0)
        LOGD("state saved (%d devices)", st.n);
}
