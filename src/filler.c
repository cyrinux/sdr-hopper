/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "filler.h"

#include <math.h>

void filler_init(filler *f, filler_kind kind, uint32_t seed)
{
    *f = (filler){.kind = kind,
                  .rng = seed ? seed : 0x9e3779b9u,
                  .window_min = -1.0,
                  .rms = FILLER_INITIAL_RMS};
}

static inline uint32_t xorshift(uint32_t *s)
{
    uint32_t x = *s;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return *s = x;
}

/* Uniform in [-1, 1). */
static inline double unit(uint32_t *s)
{
    return (double)xorshift(s) / 2147483648.0 - 1.0;
}

static inline uint8_t quant(double v)
{
    long q = lround(127.5 + v);
    return (uint8_t)(q < 0 ? 0 : (q > 255 ? 255 : q));
}

void filler_generate(filler *f, uint8_t *out, size_t n)
{
    if (f->kind == FILLER_SILENCE) {
        for (size_t i = 0; i < 2 * n; i++)
            out[i] = (uint8_t)(127 + (xorshift(&f->rng) >> 31));
        return;
    }
    /* Sum of two uniforms on [-a, a): variance 2a^2/3. */
    double a = f->rms / sqrt(2.0 / 3.0);
    for (size_t i = 0; i < 2 * n; i++)
        out[i] = quant(a * (unit(&f->rng) + unit(&f->rng)));
}

double cu8_rms(const uint8_t *buf, size_t n)
{
    if (n == 0)
        return 0.0;
    double acc = 0.0;
    for (size_t i = 0; i < 2 * n; i++) {
        double v = buf[i] - 127.5;
        acc += v * v;
    }
    return sqrt(acc / (double)(2 * n));
}

void filler_observe(filler *f, double rms)
{
    if (f->window_min < 0 || rms < f->window_min)
        f->window_min = rms;
}

void filler_window_end(filler *f)
{
    if (f->window_min < 0)
        return;
    f->hist[f->next] = f->window_min;
    f->next = (f->next + 1) % FILLER_WINDOWS;
    if (f->n_hist < FILLER_WINDOWS)
        f->n_hist++;
    f->window_min = -1.0;
    double m = f->hist[0];
    for (int i = 1; i < f->n_hist; i++)
        m = fmin(m, f->hist[i]);
    f->rms = fmax(m, FILLER_MIN_RMS);
}
