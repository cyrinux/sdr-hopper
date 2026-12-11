/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Synthetic radio: 2.4 Msps in real time. On 433, noise plus Emax-W6 bursts
 * on a lattice (period, phase, jitter, miss probability); on 1090, noise plus
 * one DF17 frame every modes_ms. A retune blocks call_ms and is followed by
 * garbage_ms of strong noise. Options: "period=8,jitter=0.02,miss=0.3,seed=1".
 * With log=<path>, every scheduled slot is appended as a JSON line. */
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"
#include "radio.h"
#include "simgen.h"
#include "timeutil.h"

#define SIM_BUF_SAMPLES (DEF_USB_BUF_BYTES / 2)

typedef struct {
    double period, phase, jitter, miss, amp, noise, call_ms, garbage_ms, modes_ms, modes_amp;
    unsigned seed;
    char log[CFG_PATH];
} sim_opts;

typedef struct {
    sim_opts o;
    pthread_t thread;
    int running;
    _Atomic int stop;
    _Atomic int band;
    _Atomic uint64_t garbage_until; /* sample index */
    _Atomic uint64_t sample;        /* samples produced */
    radio_cb cb;
    void *ctx;
    float *emax;
    size_t emax_n;
    float modes[400];
    size_t modes_n;
    uint32_t rng;
    double t0;       /* monotonic time of sample 0 */
    double wall_off; /* wall - monotonic */
    double k0;       /* first lattice index */
    double next_tx;  /* sample index of the next scheduled burst start, or -1 */
    long slot;
    FILE *logf;
    uint64_t modes_sent_1090;
} sim_impl;

static inline uint32_t xs(uint32_t *s)
{
    uint32_t x = *s;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return *s = x;
}

static inline double unif(uint32_t *s)
{
    return (double)xs(s) / 2147483648.0 - 1.0;
}

/* Approximately normal: sum of four uniforms, variance 4/3. */
static inline double gauss(uint32_t *s)
{
    return (unif(s) + unif(s) + unif(s) + unif(s)) * 0.8660254;
}

static inline uint8_t q8(double v)
{
    long x = lround(127.5 + v);
    return (uint8_t)(x < 0 ? 0 : (x > 255 ? 255 : x));
}

static void schedule_next(sim_impl *im)
{
    for (;;) {
        im->slot++;
        double t_wall = (im->k0 + (double)im->slot) * im->o.period + im->o.phase +
                        im->o.jitter * gauss(&im->rng);
        bool sent = (double)(xs(&im->rng) % 1000000u) / 1e6 >= im->o.miss;
        if (im->logf) {
            fprintf(im->logf, "{\"slot\":%ld,\"t_wall\":%.3f,\"sent\":%s}\n", im->slot, t_wall,
                    sent ? "true" : "false");
            fflush(im->logf);
        }
        if (sent) {
            im->next_tx = (t_wall - im->wall_off - im->t0) * DEF_SAMPLE_RATE;
            return;
        }
    }
}

static void add_emax(sim_impl *im, uint8_t *buf, uint64_t s0)
{
    double start = im->next_tx;
    double end = start + (double)im->emax_n;
    double b0 = (double)s0, b1 = (double)(s0 + SIM_BUF_SAMPLES);
    if (end <= b0 || start >= b1)
        return;
    for (uint64_t s = s0; s < s0 + SIM_BUF_SAMPLES; s++) {
        double k = (double)s - start;
        if (k < 0 || k >= (double)im->emax_n)
            continue;
        size_t i = (size_t)k, j = (size_t)(s - s0);
        buf[2 * j] = q8(buf[2 * j] - 127.5 + im->o.amp * im->emax[2 * i]);
        buf[2 * j + 1] = q8(buf[2 * j + 1] - 127.5 + im->o.amp * im->emax[2 * i + 1]);
    }
}

static void add_modes(sim_impl *im, uint8_t *buf, uint64_t s0)
{
    uint64_t every = (uint64_t)(im->o.modes_ms * 1e-3 * DEF_SAMPLE_RATE);
    for (uint64_t s = s0; s < s0 + SIM_BUF_SAMPLES; s++) {
        uint64_t k = s % every;
        if (k == 0 && s + im->modes_n <= s0 + SIM_BUF_SAMPLES)
            im->modes_sent_1090++;
        if (k < im->modes_n && (s - k) >= s0 && (s - k) + im->modes_n <= s0 + SIM_BUF_SAMPLES) {
            size_t j = (size_t)(s - s0);
            buf[2 * j] = q8(buf[2 * j] - 127.5 + im->o.modes_amp * im->modes[k]);
        }
    }
}

static void fill_buffer(sim_impl *im, uint8_t *buf, uint64_t s0)
{
    bool garbage = s0 < atomic_load(&im->garbage_until);
    double sigma = garbage ? 40.0 : im->o.noise;
    for (size_t i = 0; i < 2 * SIM_BUF_SAMPLES; i++)
        buf[i] = q8(sigma * gauss(&im->rng));
    if (garbage)
        return;
    if (atomic_load(&im->band) == BAND_433) {
        add_emax(im, buf, s0);
    } else {
        add_modes(im, buf, s0);
    }
    if (im->next_tx + (double)im->emax_n < (double)(s0 + SIM_BUF_SAMPLES))
        schedule_next(im);
}

static void *sim_thread(void *p)
{
    sim_impl *im = p;
    static uint8_t buf[2 * SIM_BUF_SAMPLES];
    im->t0 = mono_now();
    im->wall_off = wall_now() - im->t0;
    im->k0 = ceil((im->t0 + im->wall_off + 1.0) / im->o.period);
    im->slot = -1;
    schedule_next(im);
    double per = (double)SIM_BUF_SAMPLES / DEF_SAMPLE_RATE;
    for (uint64_t n = 0; !atomic_load(&im->stop); n++) {
        uint64_t s0 = n * SIM_BUF_SAMPLES;
        fill_buffer(im, buf, s0);
        sleep_s(im->t0 + (double)(n + 1) * per - mono_now());
        atomic_store(&im->sample, s0 + SIM_BUF_SAMPLES);
        im->cb(buf, sizeof buf, im->ctx);
    }
    return NULL;
}

static int sim_start(radio *r, radio_cb cb, void *ctx)
{
    sim_impl *im = r->impl;
    im->cb = cb;
    im->ctx = ctx;
    if (pthread_create(&im->thread, NULL, sim_thread, im) != 0)
        return -1;
    im->running = 1;
    return 0;
}

static int sim_tune(radio *r, band b)
{
    sim_impl *im = r->impl;
    uint64_t far = UINT64_MAX / 2;
    atomic_store(&im->garbage_until, far);
    sleep_s(im->o.call_ms * 1e-3);
    atomic_store(&im->band, (int)b);
    uint64_t now_s = atomic_load(&im->sample);
    atomic_store(&im->garbage_until, now_s + (uint64_t)(im->o.garbage_ms * 1e-3 * DEF_SAMPLE_RATE));
    return 0;
}

static void sim_stop(radio *r)
{
    sim_impl *im = r->impl;
    if (!im->running)
        return;
    atomic_store(&im->stop, 1);
    pthread_join(im->thread, NULL);
    im->running = 0;
    LOGI("sim: %llu Mode S frames sent while on 1090", (unsigned long long)im->modes_sent_1090);
}

static void sim_close(radio *r)
{
    sim_impl *im = r->impl;
    sim_stop(r);
    if (im->logf)
        fclose(im->logf);
    free(im->emax);
    free(im);
    free(r);
}

static const radio_ops k_ops = {sim_start, sim_tune, sim_stop, sim_close};

static int parse_opts(const char *s, sim_opts *o, char *err, size_t errlen)
{
    *o = (sim_opts){.period = 30,
                    .jitter = 0.02,
                    .amp = 20,
                    .noise = 3,
                    .call_ms = 60,
                    .garbage_ms = 20,
                    .modes_ms = 50,
                    .modes_amp = 60,
                    .seed = 1};
    char buf[512];
    snprintf(buf, sizeof buf, "%s", s ? s : "");
    for (char *sv = NULL, *t = strtok_r(buf, ",", &sv); t; t = strtok_r(NULL, ",", &sv)) {
        char *eq = strchr(t, '=');
        if (!eq)
            return snprintf(err, errlen, "sim option '%s' needs a value", t), -1;
        *eq++ = '\0';
        double v = atof(eq);
        if (strcmp(t, "log") == 0)
            snprintf(o->log, sizeof o->log, "%s", eq);
        else if (strcmp(t, "period") == 0 && v >= 1)
            o->period = v;
        else if (strcmp(t, "phase") == 0)
            o->phase = v;
        else if (strcmp(t, "jitter") == 0 && v >= 0)
            o->jitter = v;
        else if (strcmp(t, "miss") == 0 && v >= 0 && v < 1)
            o->miss = v;
        else if (strcmp(t, "amp") == 0)
            o->amp = v;
        else if (strcmp(t, "noise") == 0 && v >= 0)
            o->noise = v;
        else if (strcmp(t, "call_ms") == 0 && v >= 0)
            o->call_ms = v;
        else if (strcmp(t, "garbage_ms") == 0 && v >= 0)
            o->garbage_ms = v;
        else if (strcmp(t, "modes_ms") == 0 && v >= 1)
            o->modes_ms = v;
        else if (strcmp(t, "seed") == 0)
            o->seed = (unsigned)v;
        else if (strcmp(t, "burst_ms") != 0)
            return snprintf(err, errlen, "bad sim option '%s'", t), -1;
    }
    return 0;
}

radio *radio_sim_open(const char *opts, const radio_cfg *cfg, char *err, size_t errlen)
{
    (void)cfg;
    sim_impl *im = calloc(1, sizeof *im);
    radio *r = calloc(1, sizeof *r);
    if (!im || !r || parse_opts(opts, &im->o, err, errlen) != 0) {
        if (im && r)
            free(im->emax);
        free(im);
        free(r);
        return NULL;
    }
    im->emax_n = emax_samples(DEF_SAMPLE_RATE);
    im->emax = malloc(2 * im->emax_n * sizeof *im->emax);
    if (!im->emax) {
        free(im);
        free(r);
        return snprintf(err, errlen, "out of memory"), NULL;
    }
    emax_waveform(im->emax, im->emax_n, DEF_SAMPLE_RATE, EMAX_DEV_HZ);
    im->modes_n = modes_waveform(im->modes, 400, MODES_TEST_FRAME);
    im->rng = im->o.seed * 2654435761u + 1u;
    im->logf = im->o.log[0] ? fopen(im->o.log, "a") : NULL;
    atomic_init(&im->band, BAND_1090);
    r->ops = &k_ops;
    r->impl = im;
    snprintf(r->name, sizeof r->name, "sim");
    return r;
}
