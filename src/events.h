/* SPDX-License-Identifier: GPL-3.0-or-later */
/* rtl_433 JSON lines -> events matched against the track[] list. */
#ifndef SDR_HOPPER_EVENTS_H
#define SDR_HOPPER_EVENTS_H

#include <stdbool.h>
#include <stddef.h>

#include "config.h"

typedef struct {
    char model[CFG_STR];
    bool has_id;
    long long id;
    bool has_channel;
    int channel;
} rtl_event;

/* Parses one line. Returns 0, or -1 when it is not a JSON object with a
 * string "model" (status lines, garbage, partial lines). */
int event_parse(const char *line, rtl_event *out);

/* Index of the first matching track entry, or -1. */
int event_match(const rtl_event *ev, const track_cfg *tracks, int n);

/* Accumulates bytes from a pipe and yields complete lines. */
typedef struct {
    char buf[8192];
    size_t len;
    unsigned long overflows;
} line_buf;

/* Appends data; calls fn(line, ctx) for every complete line (without '\n').
 * Over-long lines are dropped and counted. */
void line_feed(line_buf *lb, const char *data, size_t n, void (*fn)(const char *, void *),
               void *ctx);

#endif
