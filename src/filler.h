/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Filler samples for rtl_433 while the radio is on 1090: noise whose RMS
 * follows the quietest block seen in the last few 433 windows, or near-silence. */
#ifndef SDR_HOPPER_FILLER_H
#define SDR_HOPPER_FILLER_H

#include <stddef.h>
#include <stdint.h>

#include "config.h"

typedef struct {
    filler_kind kind;
    uint32_t rng;
    double hist[FILLER_WINDOWS]; /* per-window minimum block RMS */
    int n_hist;
    int next;
    double window_min; /* running minimum in the current window, <0 if none */
    double rms;        /* current target RMS per component, in LSB */
} filler;

void filler_init(filler *f, filler_kind kind, uint32_t seed);

/* Writes n complex CU8 samples (2n bytes). */
void filler_generate(filler *f, uint8_t *out, size_t n);

/* RMS per component of n complex CU8 samples around 127.5. */
double cu8_rms(const uint8_t *buf, size_t n);

/* Feed the RMS of one decimated block received on 433. */
void filler_observe(filler *f, double rms);

/* Close the current 433 window: its minimum enters the history. */
void filler_window_end(filler *f);

#endif
