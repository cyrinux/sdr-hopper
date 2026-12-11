/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <math.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "fir.h"
#include "t.h"

#define RATE ((double)DEF_SAMPLE_RATE)

TEST(design_response)
{
    double taps[FIR_TAPS];
    fir_design(taps, FIR_TAPS, FIR_CUTOFF_HZ / RATE, FIR_KAISER_BETA);
    double sum = 0;
    for (int i = 0; i < FIR_TAPS; i++)
        sum += taps[i];
    CHECK_NEAR(sum, 1.0, 1e-12);
    CHECK_NEAR(taps[3], taps[FIR_TAPS - 4], 1e-15); /* symmetric */
    double ripple = 0;
    for (double f = 0; f <= 90e3; f += 1e3)
        ripple = fmax(ripple, fabs(fir_response_db(taps, FIR_TAPS, f / RATE)));
    CHECK(ripple < 0.5);
    double worst = -1e9;
    for (double f = 150e3; f <= 1.2e6; f += 2e3)
        worst = fmax(worst, fir_response_db(taps, FIR_TAPS, f / RATE));
    printf("    passband ripple %.3f dB, stopband from 150 kHz %.1f dB\n", ripple, worst);
    CHECK(worst <= -55.0);
}

TEST(q15_dc_gain_exact)
{
    double taps[FIR_TAPS];
    int16_t q[FIR_TAPS];
    fir_design(taps, FIR_TAPS, FIR_CUTOFF_HZ / RATE, FIR_KAISER_BETA);
    fir_quantize_q15(taps, q, FIR_TAPS);
    long s = 0;
    for (int i = 0; i < FIR_TAPS; i++)
        s += q[i];
    CHECK_EQ(s, 32768);
}

static void fill_random(uint8_t *b, size_t n, unsigned seed)
{
    srand(seed);
    for (size_t i = 0; i < n; i++)
        b[i] = (uint8_t)(rand() & 0xff);
}

TEST(split_is_bit_exact)
{
    enum { N = 50000 };
    static uint8_t in[2 * N], one[2 * N], parts[2 * N];
    fill_random(in, sizeof in, 3);
    decimator a, b;
    decim_init(&a, 3.0);
    decim_init(&b, 3.0);
    size_t n1 = decim_process(&a, in, N, one);
    CHECK_EQ(n1, N / DECIM_FACTOR);
    size_t pos = 0, outn = 0;
    unsigned s = 11;
    while (pos < N) {
        size_t step = 1 + (size_t)(rand_r(&s) % 3000);
        if (step > N - pos)
            step = N - pos;
        outn += decim_process(&b, in + 2 * pos, step, parts + 2 * outn);
        pos += step;
    }
    CHECK_EQ(outn, n1);
    CHECK(memcmp(one, parts, 2 * n1) == 0);
}

TEST(skip_keeps_phase)
{
    decimator d;
    decim_init(&d, 1.0);
    size_t total = 0, in_total = 0;
    unsigned s = 5;
    static uint8_t buf[2 * 4000], out[2 * 500];
    memset(buf, 127, sizeof buf);
    for (int i = 0; i < 1000; i++) {
        size_t n = 1 + (size_t)(rand_r(&s) % 4000);
        size_t expect = decim_out_count(&d, n);
        size_t got = (i % 2) ? decim_skip(&d, n) : decim_process(&d, buf, n, out);
        CHECK_EQ(got, expect);
        total += got;
        in_total += n;
    }
    /* Outputs land on input indices 0, 10, 20, ... of the whole stream. */
    CHECK_EQ(total, (in_total + DECIM_FACTOR - 1) / DECIM_FACTOR);
}

TEST(tone_scaling_and_clipping)
{
    enum { N = 24000 };
    static uint8_t in[2 * N], out[2 * N];
    /* 20 kHz tone, amplitude 10 LSB: in band, should come out ~gain*10. */
    for (int i = 0; i < N; i++) {
        in[2 * i] = (uint8_t)lround(127.5 + 10 * cos(2 * M_PI * 20e3 * i / RATE));
        in[2 * i + 1] = (uint8_t)lround(127.5 + 10 * sin(2 * M_PI * 20e3 * i / RATE));
    }
    decimator d;
    decim_init(&d, 3.0);
    size_t n = decim_process(&d, in, N, out);
    double acc = 0;
    for (size_t i = 100; i < n; i++) {
        double re = out[2 * i] - 127.5, im = out[2 * i + 1] - 127.5;
        acc += sqrt(re * re + im * im);
    }
    CHECK_NEAR(acc / (double)(n - 100), 30.0, 1.0);
    /* Full-scale input with gain 3 clips to 0..255 without wrapping. */
    decim_init(&d, 3.0);
    for (int i = 0; i < N; i++)
        in[2 * i] = in[2 * i + 1] = 255;
    n = decim_process(&d, in, N, out);
    CHECK_EQ(out[2 * (n - 1)], 255);
    for (int i = 0; i < N; i++)
        in[2 * i] = in[2 * i + 1] = 0;
    n = decim_process(&d, in, N, out);
    CHECK_EQ(out[2 * (n - 1)], 0);
}

TEST(out_of_band_rejected)
{
    enum { N = 48000 };
    static uint8_t in[2 * N], out[2 * N];
    for (int i = 0; i < N; i++) {
        in[2 * i] = (uint8_t)lround(127.5 + 100 * cos(2 * M_PI * 400e3 * i / RATE));
        in[2 * i + 1] = (uint8_t)lround(127.5 + 100 * sin(2 * M_PI * 400e3 * i / RATE));
    }
    decimator d;
    decim_init(&d, 1.0);
    size_t n = decim_process(&d, in, N, out);
    double peak = 0;
    for (size_t i = 100; i < n; i++)
        peak = fmax(peak, fabs(out[2 * i] - 127.5));
    CHECK(peak <= 1.5); /* 100 LSB at 400 kHz -> below one LSB */
}

int main(void)
{
    RUN(design_response);
    RUN(q15_dc_gain_exact);
    RUN(split_is_bit_exact);
    RUN(skip_keeps_phase);
    RUN(tone_scaling_and_clipping);
    RUN(out_of_band_rejected);
    T_DONE();
}
