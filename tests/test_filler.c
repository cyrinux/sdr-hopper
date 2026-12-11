/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <string.h>

#include "filler.h"
#include "t.h"

TEST(noise_rms_matches_target)
{
    filler f;
    filler_init(&f, FILLER_NOISE, 1);
    static uint8_t buf[2 * 100000];
    filler_generate(&f, buf, 100000);
    CHECK_NEAR(cu8_rms(buf, 100000), FILLER_INITIAL_RMS, 0.15);
    f.rms = 10.0;
    filler_generate(&f, buf, 100000);
    CHECK_NEAR(cu8_rms(buf, 100000), 10.0, 0.2);
}

TEST(silence_is_near_midpoint)
{
    filler f;
    filler_init(&f, FILLER_SILENCE, 0);
    uint8_t buf[2000];
    filler_generate(&f, buf, 1000);
    int ok = 1;
    for (int i = 0; i < 2000; i++)
        ok &= buf[i] == 127 || buf[i] == 128;
    CHECK(ok);
    CHECK_NEAR(cu8_rms(buf, 1000), 0.5, 0.01);
    CHECK_NEAR(cu8_rms(buf, 0), 0.0, 0);
}

TEST(rms_tracks_min_of_last_windows)
{
    filler f;
    filler_init(&f, FILLER_NOISE, 1);
    filler_window_end(&f); /* empty window: no change */
    CHECK_NEAR(f.rms, FILLER_INITIAL_RMS, 0);
    double mins[10] = {6, 5, 9, 7, 8, 8, 8, 8, 8, 8};
    for (int w = 0; w < 10; w++) {
        filler_observe(&f, mins[w] + 3);
        filler_observe(&f, mins[w]);
        filler_observe(&f, mins[w] + 1);
        filler_window_end(&f);
        if (w == 1)
            CHECK_NEAR(f.rms, 5, 1e-12);
    }
    /* Windows 2..9 remain: minimum is 7. */
    CHECK_NEAR(f.rms, 7, 1e-12);
    filler_observe(&f, 0.01);
    filler_window_end(&f);
    CHECK_NEAR(f.rms, FILLER_MIN_RMS, 1e-12);
}

int main(void)
{
    RUN(noise_rms_matches_target);
    RUN(silence_is_near_midpoint);
    RUN(rms_tracks_min_of_last_windows);
    T_DONE();
}
