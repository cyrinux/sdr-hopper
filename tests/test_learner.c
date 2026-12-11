/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <math.h>
#include <string.h>

#include "test_cfg.h"
#include "scheduler.h"
#include "t.h"

static learner_cfg lcfg(void)
{
    config c;
    test_defaults(&c);
    return c.learner;
}

TEST(measured_arrivals)
{
    /* Today's log: decodes at 0, 90, 150, 180, 210, 270 s. */
    const double t[] = {0, 90, 150, 180, 210, 270};
    learner_cfg c = lcfg();
    acq_result a;
    CHECK(acq_fit(t, 6, &c, &a));
    CHECK_NEAR(a.period, 30.0, 0.05);
    CHECK_EQ(a.span, 9);
    CHECK_NEAR(a.phi, 270.0, 0.05);
}

TEST(acquire_rejects)
{
    learner_cfg c = lcfg();
    acq_result a;
    const double one[] = {5};
    CHECK(!acq_fit(one, 1, &c, &a));
    const double same[] = {5, 5, 5};
    CHECK(!acq_fit(same, 3, &c, &a));
    /* No lattice: random-ish times. */
    const double rnd[] = {0, 13.1, 29.7, 52.2, 61.0, 80.9};
    CHECK(!acq_fit(rnd, 6, &c, &a));
    /* Period outside the bounds. */
    c.period_max_s = 20;
    const double p30[] = {0, 30, 60, 90, 120};
    CHECK(!acq_fit(p30, 5, &c, &a) || a.period <= 20);
    /* Too close for the minimum period. */
    const double close[] = {0, 2, 4, 6, 8};
    c = lcfg();
    CHECK(!acq_fit(close, 5, &c, &a));
}

TEST(fast_relock)
{
    acq_result a;
    const double ok[] = {100, 160.1};
    CHECK(acq_fast_relock(ok, 2, 30.0, &a));
    CHECK_EQ(a.span, 2);
    CHECK_NEAR(a.period, 30.0, 0);
    const double off[] = {100, 131};
    CHECK(!acq_fast_relock(off, 2, 30.0, &a));
    const double far[] = {100, 250};
    CHECK(!acq_fast_relock(far, 2, 30.0, &a));
    CHECK(!acq_fast_relock(ok, 2, 0.0, &a));
    CHECK(!acq_fast_relock(ok, 1, 30.0, &a));
}

TEST(n_lost_formula)
{
    CHECK_EQ(trk_n_lost(0.6), 16);
    CHECK_EQ(trk_n_lost(0.98), 16); /* floor */
    CHECK_EQ(trk_n_lost(0.3), 39);
    CHECK_EQ(trk_n_lost(0.1), 40);
    CHECK_EQ(trk_n_lost(0.0), 40);
    CHECK_EQ(trk_n_lost(1.0), 16);
}

static trk_params params(void)
{
    learner_cfg c = lcfg();
    return trk_params_make(&c, 100, 400);
}

TEST(window_arithmetic)
{
    trk_params p = params();
    tracker t = trk_init();
    acq_result a = {.period = 30, .phi = 1000, .sigma = 0.01, .span = 4, .n = 5};
    t = trk_lock(t, &a, 1000.5);
    CHECK_NEAR(t.phi, 1030, 1e-9);
    window w = trk_window(&t, &p, 0, INFINITY);
    CHECK_NEAR(w.margin, 0.25, 1e-12); /* 4*sqrt(0.03^2+0.05^2) = 0.233 -> min */
    CHECK_NEAR(w.open, 1030 - 0.1 - 0.4 - 0.25, 1e-9);
    CHECK_NEAR(w.close, 1030 - 0.1 + 0.25 + 0.03, 1e-9);
    CHECK_NEAR(w.deadline, w.close + 0.1 + 0.15, 1e-9);
    window w1 = trk_window(&t, &p, 1, 0.1);
    CHECK_NEAR(w1.margin, 0.1, 1e-12);
    CHECK_NEAR(w1.open, 1060 - 0.5 - 0.1, 1e-9);
}

TEST(hit_updates_and_early_advance)
{
    trk_params p = params();
    tracker t = trk_init();
    acq_result a = {.period = 30, .phi = 1000, .sigma = 0.01, .span = 4, .n = 5};
    t = trk_lock(t, &a, 1000.5);
    t = trk_on_event(t, &p, 1030.05, false);
    CHECK_EQ(t.hits, 1);
    CHECK(t.phi > 1060.0 && t.phi < 1060.1);
    CHECK(t.P > 30.0);
    /* Duplicate within 2 s is ignored. */
    tracker d = trk_on_event(t, &p, 1031.0, false);
    CHECK_EQ(d.hits, 1);
    /* Unattributable event outside verification changes nothing. */
    tracker u = trk_on_event(t, &p, 1045.0, false);
    CHECK_EQ(u.hits, 1);
    CHECK(u.st == TRK_LOCKED);
    /* Same event while verifying: lattice wrong. */
    tracker v = trk_on_event(t, &p, 1045.0, true);
    CHECK(v.st == TRK_SEARCH);
    CHECK_NEAR(v.p_old, 0, 0);
    CHECK_EQ(v.verify_fails, 1);
    CHECK_EQ(v.n_arr, 1);
}

TEST(big_residual_run_loses)
{
    trk_params p = params();
    tracker t = trk_init();
    acq_result a = {.period = 30, .phi = 1000, .sigma = 0.01, .span = 4, .n = 5};
    t = trk_lock(t, &a, 1000.5);
    for (int i = 0; i < 3; i++) {
        double m = trk_margin(&t, &p);
        t = trk_on_event(t, &p, t.phi + m + 0.1, false);
    }
    CHECK(t.st == TRK_SEARCH);
    CHECK_EQ(t.lost_count, 1);
    CHECK(t.p_old > 29 && t.p_old < 31);
}

TEST(restore_ages)
{
    trk_params p = params();
    double C[2][2] = {{0.0004, 0}, {0, 1e-8}};
    /* Saved 1 h ago with phi in the past: advanced to the next slot. */
    tracker t = trk_restore(30.0, 5000.0 - 3600.0, C, 0.03, 0.9, 3600.0, &p, 5000.0);
    CHECK(t.st == TRK_TENTATIVE);
    CHECK(t.phi > 5000.0 && t.phi <= 5030.0);
    CHECK(t.C[0][0] > 0.0004);
    /* Tentative: a hit locks. */
    tracker h = trk_on_event(t, &p, t.phi + 0.02, false);
    CHECK(h.st == TRK_LOCKED);
    /* Tentative: six misses fall back to search with the old period. */
    tracker m = trk_on_tick(t, &p, t.phi + 6 * 30.0 + 1.0);
    CHECK(m.st == TRK_SEARCH);
    CHECK_NEAR(m.p_old, 30.0, 1e-9);
    /* 30 h: too old, search with fast relock. */
    tracker o = trk_restore(30.0, 0, C, 0.03, 0.9, 30 * 3600.0, &p, 5000.0);
    CHECK(o.st == TRK_SEARCH);
    CHECK_NEAR(o.p_old, 30.0, 0);
    o = trk_on_event(o, &p, 6000.0, false);
    o = trk_on_event(o, &p, 6030.05, false);
    CHECK(o.st == TRK_LOCKED);
    /* Uncertainty too large for margin_max: search. */
    double Cbig[2][2] = {{1.0, 0}, {0, 0}};
    tracker b = trk_restore(30.0, 4990.0, Cbig, 0.03, 0.9, 10.0, &p, 5000.0);
    CHECK(b.st == TRK_SEARCH);
    /* Invalid saved period or age: fresh tracker. */
    CHECK(trk_restore(0.5, 0, C, 0, 0, 1, &p, 1).p_old == 0);
    CHECK(trk_restore(30, 0, C, 0, 0, -1, &p, 1).st == TRK_SEARCH);
    CHECK(strcmp(trk_state_name(TRK_TENTATIVE), "tentative") == 0);
    CHECK(strcmp(trk_state_name((trk_state)9), "?") == 0);
}

TEST(duty_cap_shrinks_margins)
{
    config c;
    test_defaults(&c);
    c.learner.max_433_duty = 0.05;
    c.track[0].burst_ms = 400;
    sched s = sched_init(&c, 0);
    acq_result a = {.period = 30, .phi = 100, .sigma = 0.15, .span = 4, .n = 5};
    s.trk[0] = trk_lock(s.trk[0], &a, 100);
    s.trk[0].sm = 0.2; /* natural margin 4*sqrt(0.15^2+0.2^2) = 1.0 s */
    s = sched_set_t_switch(s, 0.1);
    double caps[MAX_TRACK];
    sched_margin_caps(&s, caps);
    /* 0.05*30 = 1.5 s = 0.4 + 2m + 0.03 + 0.2 -> m = 0.435 */
    CHECK_NEAR(caps[0], 0.435, 1e-9);
    s = sched_tick(s, 101);
    CHECK(s.mode == S_LOCKED);
    CHECK_NEAR(sched_planned_duty(&s), 0.05, 1e-9);
}

TEST(want_follows_windows_and_merges)
{
    config c;
    test_defaults(&c);
    c.n_track = 2;
    c.track[0].burst_ms = 400;
    c.track[1] = c.track[0];
    c.track[1].id = 5;
    sched s = sched_set_t_switch(sched_init(&c, 0), 0.1);
    acq_result a = {.period = 30, .phi = 100, .sigma = 0.01, .span = 4, .n = 5};
    acq_result b = {.period = 30, .phi = 100.8, .sigma = 0.01, .span = 4, .n = 5};
    s.trk[0] = trk_lock(s.trk[0], &a, 100.5);
    s.trk[1] = trk_lock(s.trk[1], &b, 100.5);
    s = sched_tick(s, 101);
    CHECK(s.mode == S_LOCKED);
    /* Windows: [129.25-0.1, 130.18] and [130.05-0.1, 130.98]: merged. */
    band_want w = sched_want(&s, 110);
    CHECK(w.b == BAND_1090);
    CHECK_NEAR(w.until, 111, 1e-9); /* re-evaluated every second */
    w = sched_want(&s, 129.0);
    CHECK(w.b == BAND_1090);
    CHECK_NEAR(w.until, 129.15, 1e-9);
    w = sched_want(&s, 129.2);
    CHECK(w.b == BAND_433);
    w = sched_want(&s, 130.5); /* inside the merged part */
    CHECK(w.b == BAND_433);
    CHECK_NEAR(w.until, 130.98, 1e-9);
    w = sched_want(&s, 131.0);
    CHECK(w.b == BAND_1090);
    /* Early return: the event for device 0 and 1 arrive, windows move on. */
    s = sched_on_event(s, 0, 129.95);
    s = sched_on_event(s, 1, 130.75);
    w = sched_want(&s, 130.8);
    CHECK(w.b == BAND_1090);
}

int main(void)
{
    RUN(measured_arrivals);
    RUN(acquire_rejects);
    RUN(fast_relock);
    RUN(n_lost_formula);
    RUN(window_arithmetic);
    RUN(hit_updates_and_early_advance);
    RUN(big_residual_run_loses);
    RUN(restore_ages);
    RUN(duty_cap_shrinks_margins);
    RUN(want_follows_windows_and_merges);
    T_DONE();
}
