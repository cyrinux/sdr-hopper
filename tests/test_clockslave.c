/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <math.h>

#include "clockslave.h"
#include "t.h"

#define RATE 2400000.0
#define BUF 16384

/* Simulate `hours` of buffers whose real duration is BUF/(RATE*(1+ppm)).
 * Every pad_every-th buffer is padding (may_adjust). */
static void run(double ppm, double hours, int pad_every, double *max_err, uint64_t *slips)
{
    clockslave c;
    clockslave_init(&c, RATE, 0.25);
    clockslave_reset(&c, 0.0);
    double dt = BUF / (RATE * (1.0 + ppm * 1e-6)), now = 0;
    long n = (long)(hours * 3600.0 / dt);
    *max_err = 0;
    for (long i = 0; i < n; i++) {
        now += dt;
        cs_action a = clockslave_step(&c, now, BUF, (i % pad_every) == 0);
        clockslave_commit(&c, a.pad_before);
        if (!a.skip)
            clockslave_commit(&c, BUF);
        *max_err = fmax(*max_err, fabs(clockslave_error(&c, now)));
    }
    *slips = c.slips;
}

TEST(drift_plus_80ppm)
{
    double e;
    uint64_t s;
    /* Fast crystal: more samples than real time; we drop padding buffers. */
    run(80, 24, 50, &e, &s);
    printf("    +80 ppm: max |err| %.1f ms, %llu slips\n", e * 1e3, (unsigned long long)s);
    CHECK(e < 0.26);
    CHECK(s >= 24 && s <= 30); /* 6.9 s / 0.25 s */
}

TEST(drift_minus_80ppm)
{
    double e;
    uint64_t s;
    run(-80, 24, 50, &e, &s);
    printf("    -80 ppm: max |err| %.1f ms, %llu slips\n", e * 1e3, (unsigned long long)s);
    CHECK(e < 0.26);
    CHECK(s >= 24 && s <= 30);
}

TEST(no_drift_no_slip)
{
    double e;
    uint64_t s;
    run(0, 2, 50, &e, &s);
    CHECK_EQ(s, 0);
    CHECK(e < 0.01);
}

TEST(late_start_pads_once)
{
    clockslave c;
    clockslave_init(&c, RATE, 0.25);
    clockslave_reset(&c, 0.0);
    /* readsb started 1 s before the first buffer arrives. */
    cs_action a = clockslave_step(&c, 1.0 + BUF / RATE, BUF, true);
    CHECK_NEAR((double)a.pad_before, RATE, 2);
    CHECK(!a.skip);
    CHECK_EQ(c.slips, 1);
}

TEST(waits_for_adjustable_buffer)
{
    clockslave c;
    clockslave_init(&c, RATE, 0.25);
    /* Unset t0: first step initialises it. */
    cs_action a = clockslave_step(&c, 10.0, BUF, false);
    CHECK(a.pad_before == 0 && !a.skip);
    clockslave_commit(&c, BUF);
    /* Jump 0.5 s: behind, but data buffers must not be touched. */
    a = clockslave_step(&c, 10.5 + BUF / RATE, BUF, false);
    CHECK(a.pad_before == 0 && !a.skip);
    clockslave_commit(&c, BUF);
    a = clockslave_step(&c, 10.5 + 2 * BUF / RATE, BUF, true);
    CHECK_NEAR((double)a.pad_before, 0.5 * RATE, 2);
    CHECK_EQ(c.slips, 1);
}

int main(void)
{
    RUN(drift_plus_80ppm);
    RUN(drift_minus_80ppm);
    RUN(no_drift_no_slip);
    RUN(late_start_pads_once);
    RUN(waits_for_adjustable_buffer);
    T_DONE();
}
