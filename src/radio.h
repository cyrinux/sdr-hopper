/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Radio backends: librtlsdr, synthetic signal generator, file replay. All of
 * them deliver 2.4 Msps CU8 in fixed-size buffers from their own thread and
 * retune without stopping the stream. */
#ifndef SDR_HOPPER_RADIO_H
#define SDR_HOPPER_RADIO_H

#include <stddef.h>
#include <stdint.h>

#include "config.h"

typedef enum { BAND_1090 = 0, BAND_433 = 1 } band;

/* Called from the backend thread for every buffer; must not block. */
typedef void (*radio_cb)(const uint8_t *buf, size_t len, void *ctx);

typedef struct radio radio;

typedef struct {
    int (*start)(radio *r, radio_cb cb, void *ctx);
    int (*tune)(radio *r, band b); /* blocking; 0 or -1 */
    void (*stop)(radio *r);
    void (*close)(radio *r);
} radio_ops;

struct radio {
    const radio_ops *ops;
    void *impl;
    char name[32];
};

/* spec: "rtlsdr" | "sim:<k=v,...>" | "file:<path-prefix>". NULL on error. */
radio *radio_open(const char *spec, const radio_cfg *cfg, char *err, size_t errlen);

static inline int radio_start(radio *r, radio_cb cb, void *ctx)
{
    return r->ops->start(r, cb, ctx);
}
static inline int radio_tune(radio *r, band b)
{
    return r->ops->tune(r, b);
}
static inline void radio_stop(radio *r)
{
    r->ops->stop(r);
}
static inline void radio_close(radio *r)
{
    r->ops->close(r);
}

const char *band_name(band b);

/* Backend constructors, NULL with err set on failure. */
radio *radio_rtlsdr_open(const radio_cfg *cfg, char *err, size_t errlen);
radio *radio_sim_open(const char *opts, const radio_cfg *cfg, char *err, size_t errlen);
radio *radio_file_open(const char *prefix, const radio_cfg *cfg, char *err, size_t errlen);

#endif
