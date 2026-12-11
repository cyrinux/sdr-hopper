/* SPDX-License-Identifier: GPL-3.0-or-later */
/* --bench-retune N: alternate 1090/433 while streaming and measure the retune
 * call time, the buffers needed for the power to settle, and stream gaps. */
#include "bench.h"

#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"
#include "radio.h"
#include "timeutil.h"

#define BENCH_MAX_BUFS 400000
#define BENCH_DWELL_S 0.25
#define BENCH_REF_FROM 12
#define BENCH_REF_TO 30
#define BENCH_SETTLE_MAX 12
#define BENCH_SETTLE_DB 1.5

typedef struct {
    float pwr_db;
    double t;
} buf_stat;

typedef struct {
    band to;
    uint64_t seq_before;
    uint64_t seq_after;
    double call_s;
    int rc;
} retune_stat;

typedef struct {
    buf_stat *bufs;
    _Atomic uint64_t seq;
    uint64_t short_bufs;
} bench_ctx;

static void on_buf(const uint8_t *b, size_t len, void *p)
{
    bench_ctx *c = p;
    uint64_t s = atomic_load(&c->seq);
    if (len != DEF_USB_BUF_BYTES)
        c->short_bufs++;
    if (s < BENCH_MAX_BUFS) {
        double acc = 0;
        for (size_t i = 0; i < len; i++) {
            double v = b[i] - 127.5;
            acc += v * v;
        }
        c->bufs[s].pwr_db = (float)(10.0 * log10(acc / (double)(len ? len : 1) + 1e-9));
        c->bufs[s].t = mono_now();
    }
    atomic_store(&c->seq, s + 1);
}

static int cmp_dbl(const void *a, const void *b)
{
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static double pct(double *v, int n, double p)
{
    if (n == 0)
        return NAN;
    qsort(v, (size_t)n, sizeof *v, cmp_dbl);
    int i = (int)ceil(p * n) - 1;
    return v[i < 0 ? 0 : (i >= n ? n - 1 : i)];
}

static int settle_buffers(const bench_ctx *c, uint64_t after, uint64_t end)
{
    if (after + BENCH_REF_TO >= end)
        return -1;
    double ref[BENCH_REF_TO - BENCH_REF_FROM];
    int n = 0;
    for (uint64_t s = after + BENCH_REF_FROM; s < after + BENCH_REF_TO; s++)
        ref[n++] = c->bufs[s].pwr_db;
    double med = pct(ref, n, 0.5);
    for (int k = 0; k <= BENCH_SETTLE_MAX; k++) {
        int ok = 1;
        for (int j = 0; j < 3; j++)
            ok &= fabs(c->bufs[after + (uint64_t)(k + j)].pwr_db - med) < BENCH_SETTLE_DB;
        if (ok)
            return k;
    }
    return BENCH_SETTLE_MAX + 1;
}

static void report(const bench_ctx *c, const retune_stat *rs, int n, double elapsed)
{
    double *calls = calloc((size_t)n, sizeof *calls), *settle = calloc((size_t)n, sizeof *settle);
    uint64_t end = atomic_load(&c->seq);
    int nerr = 0, ns = 0, unsettled = 0;
    for (int i = 0; i < n; i++) {
        calls[i] = rs[i].call_s * 1e3;
        nerr += rs[i].rc != 0;
        int k = settle_buffers(c, rs[i].seq_after, end < BENCH_MAX_BUFS ? end : BENCH_MAX_BUFS);
        if (k > BENCH_SETTLE_MAX)
            unsettled++;
        if (k >= 0)
            settle[ns++] = k;
    }
    double gap_max = 0;
    for (uint64_t s = 1; s < end && s < BENCH_MAX_BUFS; s++)
        gap_max = fmax(gap_max, c->bufs[s].t - c->bufs[s - 1].t);
    double rate = (double)end * DEF_USB_BUF_BYTES / 2.0 / elapsed;
    printf("{\"retunes\":%d,\"errors\":%d,\"call_ms\":{\"p50\":%.2f,\"p90\":%.2f,\"p99\":%.2f,"
           "\"max\":%.2f},\"settle_buffers\":{\"p50\":%.0f,\"p90\":%.0f,\"p99\":%.0f,"
           "\"max\":%.0f,\"unsettled\":%d},\"buffers\":%llu,\"short_buffers\":%llu,"
           "\"max_gap_ms\":%.1f,\"effective_rate\":%.0f}\n",
           n, nerr, pct(calls, n, 0.5), pct(calls, n, 0.9), pct(calls, n, 0.99), pct(calls, n, 1.0),
           pct(settle, ns, 0.5), pct(settle, ns, 0.9), pct(settle, ns, 0.99), pct(settle, ns, 1.0),
           unsettled, (unsigned long long)end, (unsigned long long)c->short_bufs, gap_max * 1e3,
           rate);
    free(calls);
    free(settle);
}

static void write_trace(const bench_ctx *c, const retune_stat *rs, int n)
{
    const char *path = getenv("SDRH_BENCH_TRACE");
    if (!path)
        return;
    FILE *f = fopen(path, "w");
    if (!f)
        return LOGW("cannot write trace %s", path);
    uint64_t end = atomic_load(&c->seq);
    for (int i = 0; i < n; i++)
        fprintf(f, "R,%d,%s,%llu,%llu,%.3f,%d\n", i, band_name(rs[i].to),
                (unsigned long long)rs[i].seq_before, (unsigned long long)rs[i].seq_after,
                rs[i].call_s * 1e3, rs[i].rc);
    for (uint64_t s = 0; s < end && s < BENCH_MAX_BUFS; s++)
        fprintf(f, "B,%llu,%.6f,%.2f\n", (unsigned long long)s, c->bufs[s].t, c->bufs[s].pwr_db);
    fclose(f);
}

static void run_retunes(radio *r, bench_ctx *c, retune_stat *rs, int n)
{
    for (int i = 0; i < n; i++) {
        band to = (i % 2 == 0) ? BAND_433 : BAND_1090;
        rs[i].to = to;
        rs[i].seq_before = atomic_load(&c->seq);
        double t0 = mono_now();
        rs[i].rc = radio_tune(r, to);
        rs[i].call_s = mono_now() - t0;
        rs[i].seq_after = atomic_load(&c->seq);
        if (rs[i].rc != 0)
            LOGW("retune %d to %s failed", i, band_name(to));
        sleep_s(BENCH_DWELL_S);
    }
}

int bench_retune(const config *cfg, const char *radio_spec, int n)
{
    char err[256];
    if (n < 2 || n > 100000)
        return LOGE("--bench-retune needs 2..100000"), 2;
    radio *r = radio_open(radio_spec, &cfg->radio, err, sizeof err);
    if (!r)
        return LOGE("radio: %s", err), 1;
    bench_ctx c = {.bufs = calloc(BENCH_MAX_BUFS, sizeof(buf_stat))};
    retune_stat *rs = calloc((size_t)n, sizeof *rs);
    int rc = 1;
    if (c.bufs && rs && radio_tune(r, BAND_1090) == 0 && radio_start(r, on_buf, &c) == 0) {
        double t0 = mono_now();
        sleep_s(1.0);
        run_retunes(r, &c, rs, n);
        radio_stop(r);
        report(&c, rs, n, mono_now() - t0);
        write_trace(&c, rs, n);
        rc = 0;
    } else {
        LOGE("bench could not start the radio");
    }
    radio_close(r);
    free(c.bufs);
    free(rs);
    return rc;
}
