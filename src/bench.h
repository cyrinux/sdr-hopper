/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef SDR_HOPPER_BENCH_H
#define SDR_HOPPER_BENCH_H

#include "config.h"

/* Retune benchmark; prints one JSON line. Returns a process exit code. */
int bench_retune(const config *cfg, const char *radio_spec, int n);

/* Raw capture: spec "1090:10s,433:65s,1090:5s", writes <out>.cu8 and
 * <out>.json (sample index and call time of every retune). */
int record_capture(const config *cfg, const char *radio_spec, const char *spec, const char *out);

#endif
