/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Per-buffer routing of the 2.4 Msps stream (runs in the USB callback, never
 * blocks). Every buffer produces exactly one buffer's worth of samples for
 * readsb (data or padding) and the matching decimated count for rtl_433
 * (decimated data or filler), so both children see continuous real time. */
#ifndef SDR_HOPPER_ROUTER_H
#define SDR_HOPPER_ROUTER_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

#include "clockslave.h"
#include "config.h"
#include "filler.h"
#include "fir.h"
#include "ring.h"

typedef enum { ROUTE_1090 = 0, ROUTE_BLANK = 1, ROUTE_433 = 2 } route;

typedef struct {
    uint64_t buffers;
    uint64_t buf_1090;
    uint64_t buf_433;
    uint64_t buf_blank;
    uint64_t dropped_1090;
    uint64_t dropped_433;
    uint64_t clock_slips;
    uint64_t pad_inserted;
    uint64_t bufs_skipped;
} router_stats;

typedef struct {
    _Atomic uint64_t cmd;       /* (from_seq << 2) | route */
    _Atomic uint64_t seq;       /* buffers processed so far */
    _Atomic double clock_reset; /* NAN, or a new t0 for the readsb clock */
    _Atomic bool hopping;       /* false: padding may be inserted between data buffers */
    route last;
    decimator dec;
    filler fill;
    clockslave cs;
    ring *to_readsb; /* NULL when readsb is disabled */
    ring *to_rtl433;
    uint8_t pad[DEF_USB_BUF_BYTES];
    uint8_t out433[2 * (DEF_USB_BUF_BYTES / 2 / DECIM_FACTOR + 2)];
    router_stats st; /* written by the USB thread only; read with router_stats_get */
    pthread_mutex_t st_mu;
} router;

int router_init(router *r, const config *c, ring *to_readsb, ring *to_rtl433);
void router_destroy(router *r);

/* Route `rt` from buffer number from_seq on; buffers before it are BLANK.
 * from_seq = 0 applies immediately. */
void router_set(router *r, route rt, uint64_t from_seq);
uint64_t router_seq(router *r);
route router_route_for(router *r, uint64_t seq);

/* Restart readsb clock slaving: sample 0 is at monotonic time t0. */
void router_reset_clock(router *r, double t0);
void router_set_hopping(router *r, bool hopping);

/* USB thread: route one buffer received at monotonic time now. */
void router_process(router *r, const uint8_t *buf, size_t len, double now);

router_stats router_stats_get(router *r);
double router_filler_rms(router *r);

#endif
