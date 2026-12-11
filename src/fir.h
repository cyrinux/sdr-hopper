/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Kaiser-windowed low-pass design and a polyphase complex decimator for CU8. */
#ifndef SDR_HOPPER_FIR_H
#define SDR_HOPPER_FIR_H

#include <stddef.h>
#include <stdint.h>

#include "defaults.h"

/* Designs n taps (odd) of a windowed-sinc low-pass. cutoff is relative to the
 * sample rate (0..0.5). Taps are normalised to unit DC gain. */
void fir_design(double *taps, int n, double cutoff, double beta);

/* Quantises unit-gain taps to Q15 (sum preserved to within rounding). */
void fir_quantize_q15(const double *taps, int16_t *out, int n);

typedef struct {
    int16_t taps[FIR_TAPS];
    int16_t hist[2 * (FIR_TAPS - 1)]; /* last FIR_TAPS-1 complex inputs, interleaved */
    int phase;                        /* input samples to skip before the next output */
    int gain_q8;                      /* output gain, Q8 */
} decimator;

/* Decimate-by-DECIM_FACTOR with the default design and the given output gain. */
void decim_init(decimator *d, double gain);

/* Number of output samples that n_in input samples produce from the current
 * phase (also what decim_skip advances by). */
size_t decim_out_count(const decimator *d, size_t n_in);

/* Processes n_in complex CU8 samples (2*n_in bytes) and writes CU8 output.
 * Returns the number of complex output samples written. State carries over,
 * so splitting the input anywhere gives bit-identical output. */
size_t decim_process(decimator *d, const uint8_t *in, size_t n_in, uint8_t *out);

/* Advances the phase over n_in samples that are not processed, and clears the
 * history. Returns decim_out_count(d, n_in) evaluated before the call. */
size_t decim_skip(decimator *d, size_t n_in);

/* Frequency response magnitude in dB of real taps at f (relative to rate). */
double fir_response_db(const double *taps, int n, double f);

#endif
