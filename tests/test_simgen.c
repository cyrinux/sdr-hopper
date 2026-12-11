/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Unit checks of the generators, plus (when rtl_433 / readsb are in PATH)
 * decoding of generated signals by the stock decoders. */
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "fir.h"
#include "simgen.h"
#include "t.h"

#define RATE 2400000.0

static unsigned rng = 12345;
static double gauss(void)
{
    double u = (rand_r(&rng) + 1.0) / (RAND_MAX + 2.0), v = (rand_r(&rng) + 1.0) / (RAND_MAX + 2.0);
    return sqrt(-2 * log(u)) * cos(2 * M_PI * v);
}

static uint8_t q(double x)
{
    long v = lround(127.5 + x);
    return (uint8_t)(v < 0 ? 0 : v > 255 ? 255 : v);
}

TEST(frame_layout)
{
    uint8_t f[EMAX_FRAME_BYTES];
    emax_frame(f);
    CHECK_EQ(f[0], 0xff);
    CHECK_EQ(f[11], 0x54);
    unsigned s = 0;
    for (int i = 12; i < 43; i++)
        s += f[i];
    CHECK_EQ(f[43], s & 0xff);
    CHECK_EQ(f[44], 0x9e);
    CHECK_EQ(f[46], 0);
    /* 1128 bits at 90 us: 101.5 ms */
    CHECK_NEAR(emax_samples(RATE) / RATE, 0.10152, 1e-4);
}

TEST(fsk_unit_amplitude)
{
    static float iq[2 * 300000];
    size_t n = emax_waveform(iq, 300000, RATE, EMAX_DEV_HZ);
    CHECK_EQ(n, emax_samples(RATE));
    double maxdev = 0;
    for (size_t i = 0; i < n; i++)
        maxdev = fmax(maxdev, fabs(hypot(iq[2 * i], iq[2 * i + 1]) - 1.0));
    CHECK(maxdev < 1e-5);
    CHECK_EQ(emax_waveform(iq, 10, RATE, EMAX_DEV_HZ), 10);
}

TEST(modes_pulses)
{
    float a[400];
    size_t n = modes_waveform(a, 400, MODES_TEST_FRAME);
    /* (16 + 224 chips) * 6 / 5 = 288 samples */
    CHECK(n >= 288 && n <= 292);
    double sum = 0;
    for (size_t i = 0; i < n; i++)
        sum += a[i];
    /* 4 preamble chips + 112 data chips, 6 hi samples each, /5 */
    CHECK_NEAR(sum, (4 + 112) * 6 / 5.0, 0.01);
    CHECK_EQ(modes_waveform(a, 5, MODES_TEST_FRAME), 5);
}

static int have(const char *bin)
{
    char cmd[128];
    snprintf(cmd, sizeof cmd, "command -v %s >/dev/null 2>&1", bin);
    return system(cmd) == 0;
}

static int run_count(const char *cmd, const char *needle)
{
    FILE *p = popen(cmd, "r");
    char line[4096];
    int n = 0;
    while (p && fgets(line, sizeof line, p))
        n += strstr(line, needle) != NULL;
    if (p)
        pclose(p);
    return n;
}

TEST(rtl433_decodes_decimated_emax)
{
    if (!have("rtl_433")) {
        printf("    skipped: rtl_433 not in PATH\n");
        return;
    }
    size_t pre = (size_t)(0.3 * RATE), nb = emax_samples(RATE), tot = 2 * pre + nb;
    float *iq = calloc(2 * nb, sizeof *iq);
    uint8_t *raw = malloc(2 * tot), *dec = malloc(2 * tot / 10 + 64);
    emax_waveform(iq, nb, RATE, EMAX_DEV_HZ);
    for (size_t i = 0; i < tot; i++) {
        int on = i >= pre && i < pre + nb;
        raw[2 * i] = q((on ? 12 * iq[2 * (i - pre)] : 0) + 3 * gauss());
        raw[2 * i + 1] = q((on ? 12 * iq[2 * (i - pre) + 1] : 0) + 3 * gauss());
    }
    decimator d;
    decim_init(&d, 3.0);
    size_t n = decim_process(&d, raw, tot, dec);
    FILE *f = fopen("/tmp/sdrh_emax_240k.cu8", "wb");
    fwrite(dec, 1, 2 * n, f);
    fclose(f);
    int hits = run_count(
        "rtl_433 -R 215 -F json -s 240k -r cu8:/tmp/sdrh_emax_240k.cu8 2>/dev/null", "\"Emax-W6\"");
    CHECK(hits >= 1);
    if (getenv("SDRH_KEEP"))
        return;
    remove("/tmp/sdrh_emax_240k.cu8");
    free(iq);
    free(raw);
    free(dec);
}

TEST(readsb_decodes_modes)
{
    if (!have("readsb")) {
        printf("    skipped: readsb not in PATH\n");
        return;
    }
    enum { GAP = 24000, FR = 20 };
    float a[400];
    size_t n = modes_waveform(a, 400, MODES_TEST_FRAME);
    size_t tot = (size_t)FR * (GAP + n) + GAP;
    uint8_t *raw = malloc(2 * tot);
    for (size_t i = 0; i < tot; i++) {
        size_t k = i % (GAP + n);
        double s = (i < (size_t)FR * (GAP + n) && k >= GAP) ? 60 * a[k - GAP] : 0;
        raw[2 * i] = q(s + 2 * gauss());
        raw[2 * i + 1] = q(2 * gauss());
    }
    FILE *f = fopen("/tmp/sdrh_modes.uc8", "wb");
    fwrite(raw, 1, 2 * tot, f);
    fclose(f);
    int good = run_count("readsb --device-type ifile --ifile /tmp/sdrh_modes.uc8 --iformat UC8 "
                         "--stats 2>&1 | grep -E '^ +20 +accepted with correct CRC'",
                         "accepted");
    CHECK_EQ(good, 1);
    remove("/tmp/sdrh_modes.uc8");
    free(raw);
}

int main(void)
{
    RUN(frame_layout);
    RUN(fsk_unit_amplitude);
    RUN(modes_pulses);
    RUN(rtl433_decodes_decimated_emax);
    RUN(readsb_decodes_modes);
    T_DONE();
}
