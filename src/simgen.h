/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Synthetic test signals at 2.4 Msps: Emax-W6 FSK frames (rtl_433 protocol
 * 215) and Mode S DF17 squitters. Validated against the stock decoders. */
#ifndef SDR_HOPPER_SIMGEN_H
#define SDR_HOPPER_SIMGEN_H

#include <stddef.h>
#include <stdint.h>

#define EMAX_FRAME_BYTES 47
#define EMAX_REPEATS 3
#define EMAX_BIT_US 90.0
#define EMAX_DEV_HZ 40000.0
#define MODES_TEST_FRAME "8D4840D6202CC371C32CE0576098"

/* Bytes of one Emax frame (preamble, 33-byte payload with checksum, 2 zero bytes). */
void emax_frame(uint8_t out[EMAX_FRAME_BYTES]);

/* Number of samples of the FSK burst (repeats included) at rate. */
size_t emax_samples(double rate);

/* Writes the unit-amplitude complex burst (interleaved I,Q floats).
 * Returns the sample count (min of max and emax_samples). */
size_t emax_waveform(float *iq, size_t max, double rate, double dev_hz);

/* Mode S frame from hex (14 bytes for DF17) at 2.4 Msps: preamble + PPM bits
 * built at 12 MHz and averaged by 5. Real amplitude 0..1. Returns samples. */
size_t modes_waveform(float *amp, size_t max, const char *hex);

#endif
