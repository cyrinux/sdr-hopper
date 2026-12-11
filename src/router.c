/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "router.h"

#include <math.h>
#include <string.h>

int router_init(router *r, const config *c, ring *to_readsb, ring *to_rtl433)
{
    memset(r, 0, sizeof *r);
    atomic_init(&r->cmd, (uint64_t)ROUTE_1090);
    atomic_init(&r->seq, 0);
    atomic_init(&r->clock_reset, NAN);
    atomic_init(&r->hopping, true);
    r->last = ROUTE_1090;
    decim_init(&r->dec, c->rtl433.digital_gain);
    filler_init(&r->fill, c->rtl433.filler, 0x5eed1234u);
    clockslave_init(&r->cs, DEF_SAMPLE_RATE, c->radio.clock_slip_ms / 1000.0);
    memset(r->pad, PAD_VALUE, sizeof r->pad);
    r->to_readsb = to_readsb;
    r->to_rtl433 = to_rtl433;
    return pthread_mutex_init(&r->st_mu, NULL) == 0 ? 0 : -1;
}

void router_destroy(router *r)
{
    pthread_mutex_destroy(&r->st_mu);
}

void router_set(router *r, route rt, uint64_t from_seq)
{
    atomic_store(&r->cmd, (from_seq << 2) | (uint64_t)rt);
}

uint64_t router_seq(router *r)
{
    return atomic_load(&r->seq);
}

route router_route_for(router *r, uint64_t seq)
{
    uint64_t cmd = atomic_load(&r->cmd);
    return seq >= (cmd >> 2) ? (route)(cmd & 3) : ROUTE_BLANK;
}

void router_reset_clock(router *r, double t0)
{
    atomic_store(&r->clock_reset, t0);
}

void router_set_hopping(router *r, bool hopping)
{
    atomic_store(&r->hopping, hopping);
}

static void put_padding(router *r, size_t samples, router_stats *st)
{
    while (samples > 0) {
        size_t n = samples < sizeof r->pad / 2 ? samples : sizeof r->pad / 2;
        if (ring_put(r->to_readsb, r->pad, 2 * n))
            clockslave_commit(&r->cs, n);
        else
            st->dropped_1090++;
        st->pad_inserted += n;
        samples -= n;
    }
}

static void feed_readsb(router *r, route rt, const uint8_t *buf, size_t len, double now,
                        router_stats *st)
{
    double t0 = atomic_exchange(&r->clock_reset, NAN);
    if (!isnan(t0))
        clockslave_reset(&r->cs, t0);
    size_t n = len / 2;
    bool may_adjust = rt != ROUTE_1090 || !atomic_load(&r->hopping);
    uint64_t slips = r->cs.slips;
    cs_action a = clockslave_step(&r->cs, now, n, may_adjust);
    st->clock_slips += r->cs.slips - slips;
    put_padding(r, a.pad_before, st);
    if (a.skip) {
        st->bufs_skipped++;
        return;
    }
    const uint8_t *data = rt == ROUTE_1090 ? buf : r->pad;
    if (ring_put(r->to_readsb, data, len))
        clockslave_commit(&r->cs, n);
    else
        st->dropped_1090++;
}

static void feed_rtl433(router *r, route rt, const uint8_t *buf, size_t len, router_stats *st)
{
    size_t n = len / 2, n_out;
    if (rt == ROUTE_433) {
        n_out = decim_process(&r->dec, buf, n, r->out433);
        filler_observe(&r->fill, cu8_rms(r->out433, n_out));
    } else {
        if (r->last == ROUTE_433)
            filler_window_end(&r->fill);
        n_out = decim_skip(&r->dec, n);
        filler_generate(&r->fill, r->out433, n_out);
    }
    if (!ring_put(r->to_rtl433, r->out433, 2 * n_out))
        st->dropped_433++;
}

void router_process(router *r, const uint8_t *buf, size_t len, double now)
{
    uint64_t seq = atomic_load(&r->seq);
    route rt = router_route_for(r, seq);
    router_stats st = {0};
    if (len > sizeof r->pad || (len & 1))
        len = len > sizeof r->pad ? sizeof r->pad : len & ~(size_t)1;
    if (r->to_readsb)
        feed_readsb(r, rt, buf, len, now, &st);
    if (r->to_rtl433)
        feed_rtl433(r, rt, buf, len, &st);
    r->last = rt;
    pthread_mutex_lock(&r->st_mu);
    r->st.buffers++;
    r->st.buf_1090 += rt == ROUTE_1090;
    r->st.buf_433 += rt == ROUTE_433;
    r->st.buf_blank += rt == ROUTE_BLANK;
    r->st.dropped_1090 += st.dropped_1090;
    r->st.dropped_433 += st.dropped_433;
    r->st.clock_slips += st.clock_slips;
    r->st.pad_inserted += st.pad_inserted;
    r->st.bufs_skipped += st.bufs_skipped;
    pthread_mutex_unlock(&r->st_mu);
    atomic_store(&r->seq, seq + 1);
}

router_stats router_stats_get(router *r)
{
    pthread_mutex_lock(&r->st_mu);
    router_stats s = r->st;
    pthread_mutex_unlock(&r->st_mu);
    return s;
}

double router_filler_rms(router *r)
{
    return r->fill.rms;
}
