/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "fir.h"

#include <math.h>
#include <string.h>

static double bessel_i0(double x)
{
    double sum = 1.0, term = 1.0, q = x * x / 4.0;
    for (int k = 1; k < 64 && term > 1e-12 * sum; k++) {
        term *= q / ((double)k * (double)k);
        sum += term;
    }
    return sum;
}

void fir_design(double *taps, int n, double cutoff, double beta)
{
    double m = (n - 1) / 2.0, sum = 0.0, i0b = bessel_i0(beta);
    for (int i = 0; i < n; i++) {
        double x = i - m;
        double sinc = x == 0.0 ? 2.0 * cutoff : sin(2.0 * M_PI * cutoff * x) / (M_PI * x);
        double r = m > 0 ? x / m : 0.0;
        double w = bessel_i0(beta * sqrt(fmax(0.0, 1.0 - r * r))) / i0b;
        taps[i] = sinc * w;
        sum += taps[i];
    }
    for (int i = 0; i < n; i++)
        taps[i] /= sum;
}

void fir_quantize_q15(const double *taps, int16_t *out, int n)
{
    long total = 0;
    int peak = 0;
    for (int i = 0; i < n; i++) {
        out[i] = (int16_t)lround(taps[i] * 32768.0);
        total += out[i];
        if (out[i] > out[peak])
            peak = i;
    }
    /* Put the rounding residue on the centre tap so the DC gain is exact. */
    out[peak] = (int16_t)(out[peak] + (32768 - total));
}

double fir_response_db(const double *taps, int n, double f)
{
    double re = 0, im = 0;
    for (int i = 0; i < n; i++) {
        re += taps[i] * cos(2.0 * M_PI * f * i);
        im -= taps[i] * sin(2.0 * M_PI * f * i);
    }
    return 20.0 * log10(sqrt(re * re + im * im) + 1e-300);
}

void decim_init(decimator *d, double gain)
{
    double taps[FIR_TAPS];
    memset(d, 0, sizeof *d);
    fir_design(taps, FIR_TAPS, FIR_CUTOFF_HZ / DEF_SAMPLE_RATE, FIR_KAISER_BETA);
    fir_quantize_q15(taps, d->taps, FIR_TAPS);
    d->gain_q8 = (int)lround(gain * 256.0);
}

size_t decim_out_count(const decimator *d, size_t n_in)
{
    size_t ph = (size_t)d->phase;
    return n_in > ph ? (n_in - ph - 1) / DECIM_FACTOR + 1 : 0;
}

static inline int64_t floor_div_2_24(int64_t v)
{
    return v >= 0 ? v >> 24 : -((-v + (1 << 24) - 1) >> 24);
}

static inline uint8_t to_u8(int64_t acc, int gain_q8)
{
    int64_t v = 128 + floor_div_2_24(acc * gain_q8);
    return (uint8_t)(v < 0 ? 0 : (v > 255 ? 255 : v));
}

/* Input sample k of the virtual stream hist ++ in, as 2*u8-255. */
static inline int sample_at(const decimator *d, const uint8_t *in, long k, int c)
{
    if (k < FIR_TAPS - 1)
        return d->hist[2 * k + c];
    return 2 * in[2 * (k - (FIR_TAPS - 1)) + c] - 255;
}

static void one_output(const decimator *d, const uint8_t *in, long newest, uint8_t *out)
{
    int64_t ai = 0, aq = 0;
    long first = newest - (FIR_TAPS - 1);
    if (first >= FIR_TAPS - 1) {
        const uint8_t *p = in + 2 * (first - (FIR_TAPS - 1));
        for (int j = 0; j < FIR_TAPS; j++) {
            int h = d->taps[FIR_TAPS - 1 - j];
            ai += (int64_t)h * (2 * p[2 * j] - 255);
            aq += (int64_t)h * (2 * p[2 * j + 1] - 255);
        }
    } else {
        for (int j = 0; j < FIR_TAPS; j++) {
            int h = d->taps[FIR_TAPS - 1 - j];
            ai += (int64_t)h * sample_at(d, in, first + j, 0);
            aq += (int64_t)h * sample_at(d, in, first + j, 1);
        }
    }
    out[0] = to_u8(ai, d->gain_q8);
    out[1] = to_u8(aq, d->gain_q8);
}

static void keep_history(decimator *d, const uint8_t *in, size_t n_in)
{
    const int H = FIR_TAPS - 1;
    if (n_in >= (size_t)H) {
        const uint8_t *p = in + 2 * (n_in - (size_t)H);
        for (int k = 0; k < 2 * H; k++)
            d->hist[k] = (int16_t)(2 * p[k] - 255);
        return;
    }
    int keep = H - (int)n_in;
    memmove(d->hist, d->hist + 2 * n_in, (size_t)keep * 2 * sizeof d->hist[0]);
    for (size_t k = 0; k < 2 * n_in; k++)
        d->hist[2 * keep + (int)k] = (int16_t)(2 * in[k] - 255);
}

size_t decim_process(decimator *d, const uint8_t *in, size_t n_in, uint8_t *out)
{
    size_t n_out = decim_out_count(d, n_in);
    for (size_t i = 0; i < n_out; i++) {
        long newest = (long)(FIR_TAPS - 1) + d->phase + (long)(i * DECIM_FACTOR);
        one_output(d, in, newest, out + 2 * i);
    }
    d->phase = (int)((size_t)d->phase + n_out * DECIM_FACTOR - n_in);
    keep_history(d, in, n_in);
    return n_out;
}

size_t decim_skip(decimator *d, size_t n_in)
{
    size_t n_out = decim_out_count(d, n_in);
    d->phase = (int)((size_t)d->phase + n_out * DECIM_FACTOR - n_in);
    memset(d->hist, 0, sizeof d->hist);
    return n_out;
}
