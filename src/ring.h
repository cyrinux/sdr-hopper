/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Single-producer single-consumer byte ring. The producer never blocks: a
 * write that does not fit is rejected whole and counted. The consumer may
 * block with a timeout. */
#ifndef SDR_HOPPER_RING_H
#define SDR_HOPPER_RING_H

#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint8_t *buf;
    size_t cap;          /* power of two */
    _Atomic size_t head; /* total bytes written */
    _Atomic size_t tail; /* total bytes read */
    _Atomic uint64_t dropped_writes;
    _Atomic bool waiting;
    pthread_mutex_t mu;
    pthread_cond_t cv;
} ring;

/* cap is rounded up to a power of two. Returns 0 or -1 (ENOMEM). */
int ring_init(ring *r, size_t cap);
void ring_free(ring *r);

/* Producer side. Returns false (and counts a drop) when n bytes do not fit. */
bool ring_put(ring *r, const uint8_t *data, size_t n);
size_t ring_space(ring *r);

/* Consumer side. Copies up to max bytes; waits up to timeout_ms when empty.
 * Returns the byte count (0 on timeout). */
size_t ring_get(ring *r, uint8_t *out, size_t max, int timeout_ms);
size_t ring_used(ring *r);
/* Consumer side: discard everything buffered. */
void ring_discard(ring *r);
uint64_t ring_dropped(ring *r);

#endif
