/* SPDX-License-Identifier: GPL-3.0-or-later */
/* --record: write the raw 2.4 Msps stream across a list of tuning segments. */
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bench.h"
#include "log.h"
#include "radio.h"
#include "ring.h"
#include "timeutil.h"

#define REC_MAX_SEGS 16
#define REC_RING_BYTES (64u << 20)

typedef struct {
    band b;
    double secs;
} segment;

typedef struct {
    ring rg;
    FILE *out;
    _Atomic uint64_t bytes;
    _Atomic int done;
    int write_error;
} rec_ctx;

static int parse_spec(const char *spec, segment *segs, int *n)
{
    char buf[256];
    snprintf(buf, sizeof buf, "%s", spec);
    *n = 0;
    for (char *save = NULL, *tok = strtok_r(buf, ",", &save); tok;
         tok = strtok_r(NULL, ",", &save)) {
        int mhz = 0;
        double secs = 0;
        char unit = 0;
        if (*n >= REC_MAX_SEGS || sscanf(tok, "%d:%lf%c", &mhz, &secs, &unit) != 3 || unit != 's' ||
            secs <= 0 || secs > 3600 || (mhz != 1090 && mhz != 433))
            return -1;
        segs[*n] = (segment){mhz == 433 ? BAND_433 : BAND_1090, secs};
        (*n)++;
    }
    return *n > 0 ? 0 : -1;
}

static void on_buf(const uint8_t *b, size_t len, void *p)
{
    rec_ctx *c = p;
    if (ring_put(&c->rg, b, len))
        atomic_fetch_add(&c->bytes, len);
}

static void *writer(void *p)
{
    rec_ctx *c = p;
    static uint8_t buf[1 << 18];
    for (;;) {
        size_t n = ring_get(&c->rg, buf, sizeof buf, 100);
        if (n && fwrite(buf, 1, n, c->out) != n)
            c->write_error = errno ? errno : EIO;
        if (!n && atomic_load(&c->done))
            return NULL;
    }
}

static void run_segments(radio *r, rec_ctx *c, const segment *segs, int n, FILE *side)
{
    fprintf(side, "{\"sample_rate\":%u,\"retunes\":[", DEF_SAMPLE_RATE);
    for (int i = 0; i < n; i++) {
        uint64_t before = atomic_load(&c->bytes) / 2;
        double t0 = mono_now();
        int rc = radio_tune(r, segs[i].b);
        double dt = mono_now() - t0;
        uint64_t after = atomic_load(&c->bytes) / 2;
        fprintf(side,
                "%s{\"band\":\"%s\",\"sample_before\":%llu,\"sample_after\":%llu,"
                "\"call_ms\":%.3f,\"rc\":%d,\"secs\":%.3f}",
                i ? "," : "", band_name(segs[i].b), (unsigned long long)before,
                (unsigned long long)after, dt * 1e3, rc, segs[i].secs);
        if (i == 0 && radio_start(r, on_buf, c) != 0)
            break;
        sleep_s(segs[i].secs);
    }
    fprintf(side, "],\"dropped_buffers\":%llu}\n", (unsigned long long)ring_dropped(&c->rg));
}

int record_capture(const config *cfg, const char *radio_spec, const char *spec, const char *out)
{
    segment segs[REC_MAX_SEGS];
    int n = 0;
    char err[256], path[CFG_PATH + 8];
    if (!out || parse_spec(spec, segs, &n) != 0)
        return LOGE("--record needs --out and a spec like 1090:10s,433:65s"), 2;
    rec_ctx c = {0};
    snprintf(path, sizeof path, "%s.cu8", out);
    c.out = fopen(path, "wb");
    snprintf(path, sizeof path, "%s.json", out);
    FILE *side = fopen(path, "w");
    radio *r = (c.out && side) ? radio_open(radio_spec, &cfg->radio, err, sizeof err) : NULL;
    int rc = 1;
    pthread_t th;
    if (!c.out || !side)
        LOGE("cannot create %s.{cu8,json}: %s", out, strerror(errno));
    else if (!r)
        LOGE("radio: %s", err);
    else if (ring_init(&c.rg, REC_RING_BYTES) == 0 && pthread_create(&th, NULL, writer, &c) == 0) {
        run_segments(r, &c, segs, n, side);
        radio_stop(r);
        atomic_store(&c.done, 1);
        pthread_join(th, NULL);
        rc = c.write_error ? 1 : 0;
        LOGI("recorded %llu bytes, %llu dropped buffers%s", (unsigned long long)c.bytes,
             (unsigned long long)ring_dropped(&c.rg), c.write_error ? ", WRITE ERROR" : "");
        ring_free(&c.rg);
    }
    if (r)
        radio_close(r);
    if (c.out)
        fclose(c.out);
    if (side)
        fclose(side);
    return rc;
}
