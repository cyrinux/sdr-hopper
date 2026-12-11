/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Writer thread: drains a ring into a file descriptor (readsb's stdin pipe or
 * rtl_433's rtl_tcp socket). Without a descriptor, data is discarded so the
 * ring never backs up while a child restarts. */
#ifndef SDR_HOPPER_SINK_H
#define SDR_HOPPER_SINK_H

#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

#include "ring.h"

typedef struct {
    const char *name;
    ring *rg;
    pthread_t thread;
    pthread_mutex_t mu;
    int fd;      /* guarded by mu; -1 when detached */
    int in_use;  /* fd the writer is using right now, or -1 */
    int retired; /* detached while in use: the writer closes it */
    bool failed; /* write error: fd shut down, closed by the owner thread */
    _Atomic bool flush;
    _Atomic bool stop;
    _Atomic uint64_t bytes_written;
    _Atomic uint64_t bytes_discarded;
    _Atomic uint64_t write_errors;
} sink;

int sink_start(sink *s, const char *name, ring *rg);
void sink_stop(sink *s);

/* Attach a new descriptor (the sink owns it and closes it). The ring is
 * flushed first so the new reader starts with fresh samples. */
void sink_attach(sink *s, int fd);
/* Detach and close the current descriptor, if any. */
void sink_detach(sink *s);
bool sink_attached(sink *s);

#endif
