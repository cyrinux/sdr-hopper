/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Replays <prefix>.cu8 (a --record capture) in real time. Retune calls are
 * accepted and ignored: the capture already contains its own retunes. */
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"
#include "radio.h"
#include "timeutil.h"

typedef struct {
    FILE *f;
    pthread_t thread;
    _Atomic int stop;
    int running;
    radio_cb cb;
    void *ctx;
} file_impl;

static void *reader(void *p)
{
    file_impl *im = p;
    static uint8_t buf[DEF_USB_BUF_BYTES];
    double t0 = mono_now(), per_buf = (double)DEF_USB_BUF_BYTES / 2.0 / DEF_SAMPLE_RATE;
    for (uint64_t n = 0; !atomic_load(&im->stop); n++) {
        size_t got = fread(buf, 1, sizeof buf, im->f);
        if (got < sizeof buf) {
            LOGI("file radio: end of capture after %llu buffers", (unsigned long long)n);
            break;
        }
        im->cb(buf, got, im->ctx);
        sleep_s(t0 + (double)(n + 1) * per_buf - mono_now());
    }
    return NULL;
}

static int file_start(radio *r, radio_cb cb, void *ctx)
{
    file_impl *im = r->impl;
    im->cb = cb;
    im->ctx = ctx;
    if (pthread_create(&im->thread, NULL, reader, im) != 0)
        return -1;
    im->running = 1;
    return 0;
}

static int file_tune(radio *r, band b)
{
    (void)r;
    (void)b;
    return 0;
}

static void file_stop(radio *r)
{
    file_impl *im = r->impl;
    if (!im->running)
        return;
    atomic_store(&im->stop, 1);
    pthread_join(im->thread, NULL);
    im->running = 0;
}

static void file_close(radio *r)
{
    file_stop(r);
    file_impl *im = r->impl;
    fclose(im->f);
    free(im);
    free(r);
}

static const radio_ops k_ops = {file_start, file_tune, file_stop, file_close};

radio *radio_file_open(const char *prefix, const radio_cfg *cfg, char *err, size_t errlen)
{
    (void)cfg;
    char path[CFG_PATH + 8];
    snprintf(path, sizeof path, "%s.cu8", prefix);
    FILE *f = fopen(path, "rb");
    file_impl *im = f ? calloc(1, sizeof *im) : NULL;
    radio *r = im ? calloc(1, sizeof *r) : NULL;
    if (!r) {
        snprintf(err, errlen, "cannot open %s", path);
        if (f)
            fclose(f);
        free(im);
        return NULL;
    }
    im->f = f;
    r->ops = &k_ops;
    r->impl = im;
    snprintf(r->name, sizeof r->name, "file");
    return r;
}
