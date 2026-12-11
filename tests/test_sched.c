/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Scheduler + learner scenarios from PLAN 5.1, run in the simulated world. */
#include <stdio.h>
#include <string.h>

#include "test_cfg.h"
#include "t.h"
#include "world.h"

static config base_cfg(void)
{
    config c;
    test_defaults(&c);
    return c;
}

static w_stream stream(double P, double jitter, double miss)
{
    return (w_stream){.P = P, .phase = 3.0, .jitter = jitter, .miss = miss, .d_true = 0.12};
}

/* First time the device is tracking, or -1. */
static double run_until_lock(world *w, int dev, double limit)
{
    while (w->now < limit) {
        w_run(w, w->now + 1.0);
        if (w->s.trk[dev].st == TRK_LOCKED)
            return w->now;
    }
    return -1;
}

TEST(clean_lock_and_precision)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 1);
    w.st[0] = stream(30.0, 0.005, 0.0);
    w_start_streams(&w);
    double t_lock = run_until_lock(&w, 0, 600);
    /* Five arrivals at 3, 33, ..., 123 s (+ latency): lock on the fifth. */
    CHECK(t_lock > 123 && t_lock < 125);
    w_run(&w, t_lock + 20 * 30.0);
    CHECK_NEAR(w.s.trk[0].P, 30.0, 0.001);
    CHECK_EQ(w.s.trk[0].lost_count, 0);
}

TEST(odd_periods)
{
    const double periods[] = {16.0, 47.3, 60.5};
    for (int k = 0; k < 3; k++) {
        config c = base_cfg();
        world w;
        w_init(&w, &c, 10 + (uint64_t)k);
        w.st[0] = stream(periods[k], 0.005, 0.0);
        w_start_streams(&w);
        double t_lock = run_until_lock(&w, 0, 3600);
        CHECK(t_lock > 0 && t_lock < 3 + 4 * periods[k] + 2);
        w_run(&w, t_lock + 20 * periods[k] + 600);
        CHECK_NEAR(w.s.trk[0].P, periods[k], 0.001);
        CHECK_EQ(w.s.trk[0].lost_count, 0);
        CHECK(w.s.mode == S_LOCKED);
    }
}

TEST(misses_lock_on_true_period_200_seeds)
{
    int wrong = 0, lost = 0;
    for (uint64_t seed = 1; seed <= 200; seed++) {
        config c = base_cfg();
        world w;
        w_init(&w, &c, seed);
        w.st[0] = stream(30.0, 0.02, 0.4);
        w_start_streams(&w);
        w_run(&w, 7200);
        wrong += fabs(w.s.trk[0].P - 30.0) > 0.01 || w.s.trk[0].st != TRK_LOCKED;
        lost += w.s.trk[0].lost_count;
    }
    printf("    200 seeds: %d not locked on 30 s after 2 h, %d LOST\n", wrong, lost);
    CHECK_EQ(wrong, 0);
    CHECK_EQ(lost, 0);
}

TEST(misses_never_lost_24h)
{
    int lost = 0;
    double duty = 1;
    for (uint64_t seed = 1; seed <= 5; seed++) {
        config c = base_cfg();
        world w;
        w_init(&w, &c, 1000 + seed);
        w.st[0] = stream(30.0, 0.02, 0.4);
        w_start_streams(&w);
        w_run(&w, 3600);
        w.acct_from = w.now;
        w_run(&w, 86400 + 3600);
        lost += w.s.trk[0].lost_count;
        duty = fmin(duty, w_duty_1090(&w));
        CHECK_NEAR((double)w.decoded[0] / (double)w.sent[0], 0.6, 0.03);
    }
    printf("    24 h x 5: %d LOST, worst 1090 duty %.4f\n", lost, duty);
    CHECK_EQ(lost, 0);
    CHECK(duty >= 0.95);
}

TEST(drift_and_wander)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 7);
    w.st[0] = stream(30.0, 0.005, 0.0);
    w.st[0].drift_ppm = 100;
    w.st[0].wander_ppm_h = 1;
    w_start_streams(&w);
    w_run(&w, 1800);
    w.margin_from = w.now;
    w_run(&w, 86400);
    printf("    drift: max margin %.3f s, P %.6f\n", w.max_margin, w.s.trk[0].P);
    CHECK_NEAR(w.max_margin, c.learner.margin_min_s, 1e-9);
    CHECK_EQ(w.s.trk[0].lost_count, 0);
    CHECK_EQ(w.s.trk[0].misses, 0);
}

TEST(jitter_150ms)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 8);
    w.st[0] = stream(30.0, 0.150, 0.0);
    w_start_streams(&w);
    CHECK(run_until_lock(&w, 0, 1800) > 0);
    w_run(&w, 3600);
    w.acct_from = w.now;
    w.margin_from = w.now;
    w_run(&w, 4 * 3600);
    double m = trk_margin(&w.s.trk[0], &w.s.tp[0]);
    double duty433 = 1.0 - w_duty_1090(&w);
    printf("    jitter: margin %.3f s, max %.3f, 433+switch duty %.4f, decoded %ld/%ld\n", m,
           w.max_margin, duty433, w.decoded[0], w.sent[0]);
    CHECK(m > 0.3 && m < 1.0);
    CHECK(w.max_margin > 0.45 && w.max_margin < 1.2); /* widened towards 4 sigma */
    CHECK((double)w.decoded[0] / (double)w.sent[0] > 0.97);
    CHECK(duty433 <= c.learner.max_433_duty + 1e-9);
    CHECK_EQ(w.s.trk[0].lost_count, 0);
}

TEST(burst_of_misses_keeps_tracking)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 9);
    w.st[0] = stream(30.0, 0.01, 0.0);
    w.st[0].miss_from = 40;
    w.st[0].miss_to = 52; /* 12 consecutive */
    w_start_streams(&w);
    w_run(&w, 3 * 3600);
    CHECK_EQ(w.s.trk[0].lost_count, 0);
    CHECK(w.s.trk[0].st == TRK_LOCKED);
    CHECK(w.s.trk[0].misses >= 12);
}

TEST(phase_jump_relocks_fast)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 11);
    w.st[0] = stream(30.0, 0.01, 0.0);
    w.st[0].jump_at = 1800;
    w.st[0].jump_s = 7.0;
    w_start_streams(&w);
    w_run(&w, 1800);
    unsigned long hits_before = w.s.trk[0].hits;
    int n_lost = trk_n_lost(w.s.trk[0].hit_rate);
    w_run(&w, 1800 + (n_lost + 1) * 30.0);
    CHECK_EQ(w.s.trk[0].lost_count, 1);
    double t_lost = w.now;
    (void)t_lost;
    long dec0 = w.decoded[0];
    while (w.s.trk[0].st != TRK_LOCKED && w.now < 7200)
        w_run(&w, w.now + 1.0);
    CHECK(w.s.trk[0].st == TRK_LOCKED);
    CHECK(w.decoded[0] - dec0 <= 3);
    w_run(&w, w.now + 600);
    CHECK(w.s.trk[0].hits > hits_before);
    CHECK_NEAR(w.s.trk[0].P, 30.0, 0.01);
}

TEST(period_change_relocks)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 12);
    w.st[0] = stream(30.0, 0.01, 0.0);
    w.st[0].change_at = 1800;
    w.st[0].P2 = 31.0;
    w_start_streams(&w);
    w_run(&w, 5400);
    CHECK(w.s.trk[0].lost_count >= 1);
    CHECK(w.s.trk[0].st == TRK_LOCKED);
    CHECK_NEAR(w.s.trk[0].P, 31.0, 0.01);
}

TEST(alias_detected_by_verify)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 13);
    w.st[0] = stream(30.0, 0.01, 0.0);
    w.st[0].even_only_until = 400;
    w_start_streams(&w);
    double t_lock = run_until_lock(&w, 0, 600);
    CHECK(t_lock > 0);
    CHECK_NEAR(w.s.trk[0].P, 60.0, 0.05); /* locked on the alias first */
    w_run(&w, 3600);
    CHECK_EQ(w.s.trk[0].verify_fails, 1);
    CHECK(w.s.trk[0].st == TRK_LOCKED);
    CHECK_NEAR(w.s.trk[0].P, 30.0, 0.01);
}

TEST(dead_sensor_backs_off)
{
    config c = base_cfg();
    world w;
    w_init(&w, &c, 14);
    w.st[0] = stream(30.0, 0.01, 0.0);
    w.st[0].dead = true;
    w_start_streams(&w);
    w_run(&w, 700);
    CHECK(w.s.mode == S_BACKOFF);
    w_run(&w, 1600);
    CHECK(w.s.mode == S_SEARCH);
    w.acct_from = 0;
    w.t_1090 = w.t_433 = w.t_switching = 0;
    w_run(&w, 1600 + 6 * 1500.0);
    printf("    dead sensor: 1090 duty %.3f\n", w_duty_1090(&w));
    CHECK(w_duty_1090(&w) >= 0.59);
}

TEST(two_devices)
{
    config c = base_cfg();
    c.n_track = 2;
    c.track[1] = c.track[0];
    c.track[1].id = 99;
    world w;
    w_init(&w, &c, 15);
    w.st[0] = stream(30.0, 0.01, 0.1);
    w.st[1] = stream(47.0, 0.01, 0.1);
    w.st[1].phase = 11.0;
    w_start_streams(&w);
    w_run(&w, 3600);
    w.acct_from = w.now;
    w_run(&w, 4 * 3600);
    CHECK(w.s.trk[0].st == TRK_LOCKED && w.s.trk[1].st == TRK_LOCKED);
    CHECK_NEAR(w.s.trk[0].P, 30.0, 0.01);
    CHECK_NEAR(w.s.trk[1].P, 47.0, 0.01);
    double duty433 = 1.0 - w_duty_1090(&w);
    printf("    two devices: 433+switch duty %.4f, decoded %ld/%ld and %ld/%ld\n", duty433,
           w.decoded[0], w.sent[0], w.decoded[1], w.sent[1]);
    CHECK(duty433 <= c.learner.max_433_duty);
    CHECK((double)w.decoded[0] / (double)w.sent[0] > 0.85);
    CHECK((double)w.decoded[1] / (double)w.sent[1] > 0.85);
}

TEST(override_modes)
{
    config c = base_cfg();
    sched s = sched_init(&c, 0);
    CHECK(s.mode == S_SEARCH);
    CHECK(sched_want(&s, 0).b == BAND_433);
    s = sched_set_override(s, MODE_ADSB_ONLY, 1);
    CHECK(s.mode == S_FIXED_1090);
    CHECK(sched_want(&s, 1).b == BAND_1090);
    s = sched_set_override(s, MODE_RTL433_ONLY, 2);
    CHECK(s.mode == S_FIXED_433);
    CHECK_NEAR(sched_planned_duty(&s), 1.0, 0);
    s = sched_set_override(s, MODE_AUTO, 3);
    CHECK(s.mode == S_SEARCH);
    CHECK(strcmp(sched_mode_name(S_BACKOFF), "backoff") == 0);
    CHECK(strcmp(sched_mode_name((sched_mode)42), "?") == 0);
    s = sched_on_event(s, 7, 4); /* out-of-range device is ignored */
    CHECK(s.mode == S_SEARCH);
}

int main(void)
{
    RUN(clean_lock_and_precision);
    RUN(odd_periods);
    RUN(misses_lock_on_true_period_200_seeds);
    RUN(misses_never_lost_24h);
    RUN(drift_and_wander);
    RUN(jitter_150ms);
    RUN(burst_of_misses_keeps_tracking);
    RUN(phase_jump_relocks_fast);
    RUN(period_change_relocks);
    RUN(alias_detected_by_verify);
    RUN(dead_sensor_backs_off);
    RUN(two_devices);
    RUN(override_modes);
    T_DONE();
}
