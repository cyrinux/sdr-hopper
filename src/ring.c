/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "ring.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

int ring_init(ring *r, size_t cap)
{
    size_t c = 1;
    while (c < cap)
        c <<= 1;
    memset(r, 0, sizeof *r);
    r->buf = malloc(c);
    if (!r->buf)
        return -1;
    r->cap = c;
    atomic_init(&r->head, 0);
    atomic_init(&r->tail, 0);
    atomic_init(&r->dropped_writes, 0);
    atomic_init(&r->waiting, false);
    pthread_condattr_t ca;
    pthread_condattr_init(&ca);
    pthread_condattr_setclock(&ca, CLOCK_MONOTONIC); /* immune to wall-clock steps */
    int cv_rc = pthread_cond_init(&r->cv, &ca);
    pthread_condattr_destroy(&ca);
    if (pthread_mutex_init(&r->mu, NULL) != 0 || cv_rc != 0) {
        free(r->buf);
        r->buf = NULL;
        return -1;
    }
    return 0;
}

void ring_free(ring *r)
{
    if (!r->buf)
        return;
    pthread_cond_destroy(&r->cv);
    pthread_mutex_destroy(&r->mu);
    free(r->buf);
    r->buf = NULL;
}

size_t ring_used(ring *r)
{
    return atomic_load_explicit(&r->head, memory_order_acquire) -
           atomic_load_explicit(&r->tail, memory_order_acquire);
}

size_t ring_space(ring *r)
{
    return r->cap - ring_used(r);
}

uint64_t ring_dropped(ring *r)
{
    return atomic_load(&r->dropped_writes);
}

static void copy_in(ring *r, size_t pos, const uint8_t *src, size_t n)
{
    size_t off = pos & (r->cap - 1);
    size_t first = r->cap - off < n ? r->cap - off : n;
    memcpy(r->buf + off, src, first);
    memcpy(r->buf, src + first, n - first);
}

static void copy_out(ring *r, size_t pos, uint8_t *dst, size_t n)
{
    size_t off = pos & (r->cap - 1);
    size_t first = r->cap - off < n ? r->cap - off : n;
    memcpy(dst, r->buf + off, first);
    memcpy(dst + first, r->buf, n - first);
}

bool ring_put(ring *r, const uint8_t *data, size_t n)
{
    size_t head = atomic_load_explicit(&r->head, memory_order_relaxed);
    size_t tail = atomic_load_explicit(&r->tail, memory_order_acquire);
    if (n > r->cap - (head - tail)) {
        atomic_fetch_add(&r->dropped_writes, 1);
        return false;
    }
    copy_in(r, head, data, n);
    atomic_store_explicit(&r->head, head + n, memory_order_release);
    atomic_thread_fence(memory_order_seq_cst); /* pairs with the fence in wait_data */
    if (atomic_load(&r->waiting)) {
        pthread_mutex_lock(&r->mu);
        pthread_cond_signal(&r->cv);
        pthread_mutex_unlock(&r->mu);
    }
    return true;
}

static void wait_data(ring *r, int timeout_ms)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    ts.tv_sec += timeout_ms / 1000;
    ts.tv_nsec += (long)(timeout_ms % 1000) * 1000000L;
    if (ts.tv_nsec >= 1000000000L) {
        ts.tv_sec++;
        ts.tv_nsec -= 1000000000L;
    }
    pthread_mutex_lock(&r->mu);
    atomic_store(&r->waiting, true);
    atomic_thread_fence(memory_order_seq_cst);
    int rc = 0;
    while (ring_used(r) == 0 && rc != ETIMEDOUT)
        rc = pthread_cond_timedwait(&r->cv, &r->mu, &ts);
    atomic_store(&r->waiting, false);
    pthread_mutex_unlock(&r->mu);
}

size_t ring_get(ring *r, uint8_t *out, size_t max, int timeout_ms)
{
    if (ring_used(r) == 0 && timeout_ms > 0)
        wait_data(r, timeout_ms);
    size_t tail = atomic_load_explicit(&r->tail, memory_order_relaxed);
    size_t head = atomic_load_explicit(&r->head, memory_order_acquire);
    size_t n = head - tail < max ? head - tail : max;
    if (n == 0)
        return 0;
    copy_out(r, tail, out, n);
    atomic_store_explicit(&r->tail, tail + n, memory_order_release);
    return n;
}

void ring_discard(ring *r)
{
    atomic_store_explicit(&r->tail, atomic_load_explicit(&r->head, memory_order_acquire),
                          memory_order_release);
}
