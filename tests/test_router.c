/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdlib.h>
#include <string.h>

#include "test_cfg.h"
#include "router.h"
#include "t.h"

#define BUFB DEF_USB_BUF_BYTES
#define DT (BUFB / 2.0 / DEF_SAMPLE_RATE)

typedef struct {
    config cfg;
    ring a, b;
    router r;
} rig;

static void rig_init(rig *g, size_t cap_a, size_t cap_b)
{
    test_defaults(&g->cfg);
    ring_init(&g->a, cap_a);
    ring_init(&g->b, cap_b);
    router_init(&g->r, &g->cfg, &g->a, &g->b);
}

static void rig_free(rig *g)
{
    router_destroy(&g->r);
    ring_free(&g->a);
    ring_free(&g->b);
}

static size_t drain(ring *rg, uint8_t *dst, size_t max)
{
    size_t n = 0, got;
    while ((got = ring_get(rg, dst ? dst + n : (uint8_t[65536]){0}, dst ? max - n : 65536, 0)))
        n += got;
    return n;
}

TEST(byte_counts_exact_over_random_routes)
{
    rig g;
    rig_init(&g, 1 << 22, 1 << 20);
    static uint8_t buf[BUFB];
    memset(buf, 200, sizeof buf);
    srand(42);
    size_t out_a = 0, out_b = 0;
    double now = 0;
    for (int i = 0; i < 10000; i++) {
        router_set(&g.r, (route)(rand() % 3), router_seq(&g.r) + (uint64_t)(rand() % 3));
        now += DT;
        router_process(&g.r, buf, sizeof buf, now);
        out_a += drain(&g.a, NULL, 0);
        out_b += drain(&g.b, NULL, 0);
    }
    CHECK_EQ(out_a, 10000ull * BUFB);
    CHECK_EQ(out_b, 10000ull * BUFB / DECIM_FACTOR); /* 16384*10000/10 samples * 2 bytes */
    router_stats s = router_stats_get(&g.r);
    CHECK_EQ(s.buffers, 10000);
    CHECK_EQ(s.buf_1090 + s.buf_433 + s.buf_blank, 10000);
    CHECK_EQ(s.dropped_1090 + s.dropped_433 + s.clock_slips, 0);
    rig_free(&g);
}

TEST(routes_and_padding_content)
{
    rig g;
    rig_init(&g, 1 << 20, 1 << 20);
    static uint8_t buf[BUFB], out[BUFB];
    memset(buf, 200, sizeof buf);
    double now = DT;
    router_set(&g.r, ROUTE_1090, 0);
    router_process(&g.r, buf, sizeof buf, now);
    CHECK_EQ(drain(&g.a, out, sizeof out), BUFB);
    CHECK(out[0] == 200 && out[BUFB - 1] == 200);
    drain(&g.b, NULL, 0);
    /* 433 from seq+2: next two buffers are BLANK. */
    router_set(&g.r, ROUTE_433, router_seq(&g.r) + 2);
    CHECK_EQ(router_route_for(&g.r, router_seq(&g.r)), ROUTE_BLANK);
    CHECK_EQ(router_route_for(&g.r, router_seq(&g.r) + 2), ROUTE_433);
    for (int i = 0; i < 3; i++) {
        now += DT;
        router_process(&g.r, buf, sizeof buf, now);
        CHECK_EQ(drain(&g.a, out, sizeof out), BUFB);
        CHECK(out[0] == PAD_VALUE && out[BUFB - 1] == PAD_VALUE);
    }
    router_stats s = router_stats_get(&g.r);
    CHECK_EQ(s.buf_blank, 2);
    CHECK_EQ(s.buf_433, 1);
    rig_free(&g);
}

TEST(filler_follows_quiet_433)
{
    rig g;
    rig_init(&g, 1 << 22, 1 << 20);
    static uint8_t buf[BUFB];
    srand(1);
    /* 433 input: noise of about +/-6 LSB. */
    for (size_t i = 0; i < BUFB; i++)
        buf[i] = (uint8_t)(122 + rand() % 12);
    double now = 0;
    router_set(&g.r, ROUTE_433, 0);
    for (int i = 0; i < 20; i++)
        router_process(&g.r, buf, sizeof buf, now += DT);
    router_set(&g.r, ROUTE_1090, 0);
    router_process(&g.r, buf, sizeof buf, now += DT);
    double rms = router_filler_rms(&g.r);
    /* Averaging 10 inputs (rms 3.45) then gain 3: about 3.45/sqrt(10)*3*k. */
    CHECK(rms > 1.5 && rms < 6.0);
    rig_free(&g);
}

TEST(overflow_counted)
{
    rig g;
    rig_init(&g, BUFB, 4096);
    static uint8_t buf[BUFB];
    memset(buf, 127, sizeof buf);
    router_process(&g.r, buf, sizeof buf, DT);
    router_process(&g.r, buf, sizeof buf, 2 * DT);
    router_stats s = router_stats_get(&g.r);
    CHECK_EQ(s.dropped_1090, 1);
    CHECK(s.dropped_433 >= 1);
    rig_free(&g);
}

TEST(clock_reset_inserts_padding)
{
    rig g;
    rig_init(&g, 1 << 23, 1 << 20);
    static uint8_t buf[BUFB];
    memset(buf, 127, sizeof buf);
    router_reset_clock(&g.r, 0.0);
    router_set(&g.r, ROUTE_BLANK, 0);
    /* First buffer arrives 1 s after readsb started. */
    router_process(&g.r, buf, sizeof buf, 1.0 + DT);
    router_stats s = router_stats_get(&g.r);
    CHECK_EQ(s.clock_slips, 1);
    CHECK_NEAR((double)s.pad_inserted, DEF_SAMPLE_RATE, 2);
    CHECK_NEAR((double)ring_used(&g.a), 2.0 * DEF_SAMPLE_RATE + BUFB, 4);
    /* With hopping off, data buffers may be adjusted too. */
    router_set_hopping(&g.r, false);
    router_set(&g.r, ROUTE_1090, 0);
    router_process(&g.r, buf, sizeof buf, 2.0 + 2 * DT);
    s = router_stats_get(&g.r);
    CHECK_EQ(s.clock_slips, 2);
    rig_free(&g);
}

TEST(disabled_readsb)
{
    config c;
    test_defaults(&c);
    ring b;
    ring_init(&b, 1 << 20);
    router r;
    router_init(&r, &c, NULL, &b);
    static uint8_t buf[BUFB + 3];
    router_process(&r, buf, sizeof buf, DT); /* oversize, odd length is clamped */
    CHECK_EQ(ring_used(&b), 2 * 1639);       /* first output at sample 0: ceil(16384 / 10) */
    router_destroy(&r);
    ring_free(&b);
}

int main(void)
{
    RUN(byte_counts_exact_over_random_routes);
    RUN(routes_and_padding_content);
    RUN(filler_follows_quiet_433);
    RUN(overflow_counted);
    RUN(clock_reset_inserts_padding);
    RUN(disabled_readsb);
    T_DONE();
}
