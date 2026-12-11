/* SPDX-License-Identifier: GPL-3.0-or-later */
/* librtlsdr backend. Uses only API common to osmocom rtl-sdr and rtl-sdr-blog. */
#include <pthread.h>
#include <stdatomic.h>
#include <rtl-sdr.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"
#include "radio.h"
#include "timeutil.h"

typedef struct {
    rtlsdr_dev_t *dev;
    radio_cfg cfg;
    pthread_t thread;
    int running;
    _Atomic int reader_done;
    radio_cb cb;
    void *ctx;
    int gains[64];
    int n_gains;
    int cur_gain; /* last applied gain setting, or GAIN_MAX - 1 when unknown */
} rtl_impl;

static void on_buffer(unsigned char *buf, uint32_t len, void *ctx)
{
    rtl_impl *im = ctx;
    im->cb(buf, len, im->ctx);
}

static void *reader(void *p)
{
    rtl_impl *im = p;
    int rc = rtlsdr_read_async(im->dev, on_buffer, im, DEF_USB_BUFFERS, DEF_USB_BUF_BYTES);
    if (rc != 0)
        LOGE("rtlsdr_read_async returned %d", rc);
    LOGI("rtlsdr reader thread exits");
    atomic_store(&im->reader_done, 1);
    return NULL;
}

static int nearest_gain(const rtl_impl *im, int tenths)
{
    int best = im->gains[0];
    for (int i = 1; i < im->n_gains; i++)
        if (abs(im->gains[i] - tenths) < abs(best - tenths))
            best = im->gains[i];
    return best;
}

static int apply_gain(rtl_impl *im, int setting)
{
    if (setting == im->cur_gain)
        return 0;
    int rc;
    if (setting == GAIN_AUTO) {
        rc = rtlsdr_set_tuner_gain_mode(im->dev, 0);
    } else {
        int g = setting == GAIN_MAX ? im->gains[im->n_gains - 1] : nearest_gain(im, setting);
        rc = rtlsdr_set_tuner_gain_mode(im->dev, 1);
        if (rc == 0)
            rc = rtlsdr_set_tuner_gain(im->dev, g);
    }
    if (rc != 0) {
        LOGW("rtlsdr gain setting %d failed (%d)", setting, rc);
        im->cur_gain = GAIN_MAX - 1;
        return -1;
    }
    im->cur_gain = setting;
    return 0;
}

static int rtl_tune(radio *r, band b)
{
    rtl_impl *im = r->impl;
    int gain = b == BAND_433 ? im->cfg.gain_433 : im->cfg.gain_1090;
    uint32_t f = b == BAND_433 ? im->cfg.freq_433 : im->cfg.freq_1090;
    int rc_gain = apply_gain(im, gain);
    int rc = rtlsdr_set_center_freq(im->dev, f);
    for (int i = 0; rc != 0 && i < RETUNE_RETRIES; i++) {
        LOGW("rtlsdr_set_center_freq(%u) failed (%d), retrying", f, rc);
        rc = rtlsdr_set_center_freq(im->dev, f);
    }
    return (rc == 0 && rc_gain == 0) ? 0 : -1;
}

static int rtl_start(radio *r, radio_cb cb, void *ctx)
{
    rtl_impl *im = r->impl;
    im->cb = cb;
    im->ctx = ctx;
    if (rtlsdr_reset_buffer(im->dev) != 0)
        LOGW("rtlsdr_reset_buffer failed");
    atomic_store(&im->reader_done, 0);
    if (pthread_create(&im->thread, NULL, reader, im) != 0)
        return LOGE("cannot start rtlsdr reader thread"), -1;
    im->running = 1;
    return 0;
}

static void rtl_stop(radio *r)
{
    rtl_impl *im = r->impl;
    if (!im->running)
        return;
    /* cancel_async is ignored until read_async has started streaming, so
     * repeat it until the reader is gone (stop right after start). */
    for (int i = 0; i < 300 && !atomic_load(&im->reader_done); i++) {
        rtlsdr_cancel_async(im->dev);
        sleep_s(0.01);
    }
    if (!atomic_load(&im->reader_done)) {
        LOGE("rtlsdr reader did not stop; leaving it behind");
        pthread_detach(im->thread);
    } else {
        pthread_join(im->thread, NULL);
    }
    im->running = 0;
}

static void rtl_close(radio *r)
{
    rtl_impl *im = r->impl;
    rtl_stop(r);
    rtlsdr_close(im->dev);
    free(im);
    free(r);
}

static const radio_ops k_ops = {rtl_start, rtl_tune, rtl_stop, rtl_close};

static int configure(rtl_impl *im, char *err, size_t errlen)
{
    rtlsdr_dev_t *d = im->dev;
    if (rtlsdr_set_sample_rate(d, DEF_SAMPLE_RATE) != 0)
        return snprintf(err, errlen, "cannot set sample rate"), -1;
    if (im->cfg.ppm != 0 && rtlsdr_set_freq_correction(d, im->cfg.ppm) != 0)
        return snprintf(err, errlen, "cannot set ppm %d", im->cfg.ppm), -1;
    if (rtlsdr_set_bias_tee(d, im->cfg.bias_tee ? 1 : 0) != 0 && im->cfg.bias_tee)
        return snprintf(err, errlen, "cannot enable bias tee"), -1;
    if (rtlsdr_set_agc_mode(d, 0) != 0)
        LOGW("cannot disable RTL2832 AGC");
    im->n_gains = rtlsdr_get_tuner_gains(d, NULL);
    if (im->n_gains <= 0 || im->n_gains > 64)
        return snprintf(err, errlen, "tuner reports %d gains", im->n_gains), -1;
    rtlsdr_get_tuner_gains(d, im->gains);
    im->cur_gain = GAIN_MAX - 1;
    return 0;
}

radio *radio_rtlsdr_open(const radio_cfg *cfg, char *err, size_t errlen)
{
    int count = (int)rtlsdr_get_device_count();
    if (cfg->device >= count) {
        snprintf(err, errlen, "rtlsdr device %d not found (%d present)", cfg->device, count);
        return NULL;
    }
    rtl_impl *im = calloc(1, sizeof *im);
    radio *r = calloc(1, sizeof *r);
    if (!im || !r) {
        free(im);
        free(r);
        snprintf(err, errlen, "out of memory");
        return NULL;
    }
    im->cfg = *cfg;
    if (rtlsdr_open(&im->dev, (uint32_t)cfg->device) != 0) {
        snprintf(err, errlen, "cannot open rtlsdr device %d (busy, or kernel DVB driver?)",
                 cfg->device);
        free(im);
        free(r);
        return NULL;
    }
    if (configure(im, err, errlen) != 0) {
        rtlsdr_close(im->dev);
        free(im);
        free(r);
        return NULL;
    }
    LOGI("rtlsdr device %d: %s, %d gains, max %.1f dB", cfg->device,
         rtlsdr_get_device_name((uint32_t)cfg->device), im->n_gains,
         im->gains[im->n_gains - 1] / 10.0);
    r->ops = &k_ops;
    r->impl = im;
    snprintf(r->name, sizeof r->name, "rtlsdr:%d", cfg->device);
    return r;
}
