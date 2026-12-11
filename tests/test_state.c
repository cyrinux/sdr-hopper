/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "state.h"
#include "t.h"
#include "world.h"

static config cfg2(void)
{
    config c;
    config_defaults(&c);
    c.n_track = 2;
    c.track[1] = c.track[0];
    snprintf(c.track[1].model, sizeof c.track[1].model, "Other");
    c.track[1].id = 9;
    c.track[1].has_channel = true;
    c.track[1].channel = 3;
    return c;
}

TEST(roundtrip_encode_decode)
{
    config c = cfg2();
    sched s = sched_init(&c, 100);
    acq_result a = {.period = 30.0004, .phi = 120, .sigma = 0.02, .span = 6, .n = 5};
    s.trk[0] = trk_lock(s.trk[0], &a, 121);
    s.trk[1].p_old = 47.0;
    saved_state st = state_capture(&s, &c, 200.0, 1.8e9);
    CHECK_EQ(st.n, 2);
    char *txt = state_encode(&st);
    CHECK(txt != NULL);
    saved_state back;
    CHECK_EQ(state_decode(txt, &back), 0);
    free(txt);
    CHECK_EQ(back.n, 2);
    CHECK(back.dev[0].tracking);
    CHECK_NEAR(back.dev[0].P, 30.0004, 1e-9);
    CHECK_NEAR(back.dev[0].phi_unix, s.trk[0].phi - 200.0 + 1.8e9, 1e-6);
    CHECK_NEAR(back.dev[0].C[0][1], s.trk[0].C[0][1], 1e-15);
    CHECK(!back.dev[1].tracking);
    CHECK(back.dev[1].has_channel && back.dev[1].channel == 3);
    CHECK_NEAR(back.saved_unix, 1.8e9, 1e-3);
}

TEST(decode_rejects_garbage)
{
    saved_state st;
    CHECK_EQ(state_decode("nope", &st), -1);
    CHECK_EQ(state_decode("{\"version\":2,\"saved_unix\":1,\"devices\":[]}", &st), -1);
    CHECK_EQ(state_decode("{\"version\":1,\"saved_unix\":1,\"devices\":[{\"model\":5}]}", &st), 0);
    CHECK_EQ(st.n, 0);
}

TEST(file_save_load_and_apply_after_one_hour)
{
    config c = cfg2();
    sched s = sched_init(&c, 100);
    acq_result a = {.period = 30.0, .phi = 120, .sigma = 0.02, .span = 6, .n = 5};
    s.trk[0] = trk_lock(s.trk[0], &a, 121);
    s.trk[1].p_old = 47.0;
    char path[] = "/tmp/sdrh_state_XXXXXX";
    int fd = mkstemp(path);
    close(fd);
    saved_state st = state_capture(&s, &c, 200.0, 1.8e9);
    CHECK_EQ(state_save(path, &st), 0);
    saved_state back;
    CHECK_EQ(state_load(path, &back), 0);
    /* New process 1 h later, different monotonic origin. */
    sched n = sched_init(&c, 50.0);
    n = state_apply(n, &back, &c, 50.0, 1.8e9 + 3600.0);
    CHECK(n.trk[0].st == TRK_TENTATIVE);
    CHECK(n.trk[0].phi > 50.0 && n.trk[0].phi <= 80.0);
    CHECK(n.trk[1].st == TRK_SEARCH);
    CHECK_NEAR(n.trk[1].p_old, 47.0, 0);
    unlink(path);
    CHECK_EQ(state_load(path, &back), -1);
    CHECK_EQ(state_save("/nonexistent/dir/state.json", &st), -1);
}

TEST(restart_resumes_tentative_then_locked_in_world)
{
    config c;
    config_defaults(&c);
    world w;
    w_init(&w, &c, 21);
    w.st[0] = (w_stream){.P = 30, .phase = 3, .jitter = 0.01, .d_true = 0.12};
    w_start_streams(&w);
    w_run(&w, 1800);
    CHECK(w.s.trk[0].st == TRK_LOCKED);
    saved_state st = state_capture(&w.s, &c, w.now, 1.8e9 + w.now);
    /* Restart 1 h later: same world clock keeps running. */
    w_run(&w, 1800 + 3600);
    sched fresh = sched_set_t_switch(sched_init(&c, w.now), 0.1);
    w.s = state_apply(fresh, &st, &c, w.now, 1.8e9 + w.now);
    CHECK(w.s.trk[0].st == TRK_TENTATIVE);
    CHECK(w.s.mode == S_LOCKED);
    w_run(&w, w.now + 65);
    CHECK(w.s.trk[0].st == TRK_LOCKED);
    CHECK_EQ(w.s.trk[0].lost_count, 0);
    /* Restart 30 h later: search with fast relock. */
    st = state_capture(&w.s, &c, w.now, 1.8e9 + w.now);
    fresh = sched_set_t_switch(sched_init(&c, w.now), 0.1);
    w.s = state_apply(fresh, &st, &c, w.now, 1.8e9 + w.now + 30 * 3600.0);
    CHECK(w.s.trk[0].st == TRK_SEARCH);
    CHECK(w.s.mode == S_SEARCH);
    long before = w.decoded[0];
    while (w.s.trk[0].st != TRK_LOCKED && w.now < 1e6)
        w_run(&w, w.now + 1);
    CHECK(w.decoded[0] - before <= 3);
}

int main(void)
{
    RUN(roundtrip_encode_decode);
    RUN(decode_rejects_garbage);
    RUN(file_save_load_and_apply_after_one_hour);
    RUN(restart_resumes_tentative_then_locked_in_world);
    T_DONE();
}
