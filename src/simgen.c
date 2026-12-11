/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "simgen.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

static const uint8_t k_preamble[12] = {0xff, 0xff, 0x80, 0x00, 0xaa, 0xaa,
                                       0xaa, 0xaa, 0xaa, 0xca, 0xca, 0x54};
/* Sample payload from the rtl_433 decoder comment (31 bytes before checksum). */
static const uint8_t k_payload[31] = {
    0xaa, 0x04, 0x59, 0x41, 0x06, 0x1f, 0x42, 0x01, 0x01, 0x01, 0x81, 0x01, 0x16, 0x01, 0x01, 0x01,
    0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x9d};

void emax_frame(uint8_t out[EMAX_FRAME_BYTES])
{
    unsigned sum = 0;
    memcpy(out, k_preamble, sizeof k_preamble);
    memcpy(out + 12, k_payload, sizeof k_payload);
    for (size_t i = 0; i < sizeof k_payload; i++)
        sum += k_payload[i];
    out[43] = (uint8_t)(sum & 0xff);
    out[44] = 0x9e;
    out[45] = out[46] = 0;
}

size_t emax_samples(double rate)
{
    size_t bits = (size_t)EMAX_FRAME_BYTES * 8 * EMAX_REPEATS;
    return (size_t)((double)bits * rate * EMAX_BIT_US * 1e-6);
}

size_t emax_waveform(float *iq, size_t max, double rate, double dev_hz)
{
    uint8_t frame[EMAX_FRAME_BYTES];
    emax_frame(frame);
    size_t n = emax_samples(rate), nbits = (size_t)EMAX_FRAME_BYTES * 8 * EMAX_REPEATS;
    double spb = rate * EMAX_BIT_US * 1e-6, phase = 0.0;
    if (n > max)
        n = max;
    for (size_t i = 0; i < n; i++) {
        size_t b = (size_t)((double)i / spb);
        if (b >= nbits)
            b = nbits - 1;
        size_t byte = (b / 8) % EMAX_FRAME_BYTES;
        int bit = (frame[byte] >> (7 - b % 8)) & 1;
        phase += 2.0 * M_PI * (bit ? dev_hz : -dev_hz) / rate;
        iq[2 * i] = (float)cos(phase);
        iq[2 * i + 1] = (float)sin(phase);
    }
    return n;
}

static int hex_nibble(char c)
{
    if (c >= '0' && c <= '9')
        return c - '0';
    if (c >= 'a' && c <= 'f')
        return c - 'a' + 10;
    if (c >= 'A' && c <= 'F')
        return c - 'A' + 10;
    return -1;
}

size_t modes_waveform(float *amp, size_t max, const char *hex)
{
    enum { CH = 6, MAXBITS = 112, HI = (16 + 2 * MAXBITS) * CH + 10 };
    float hi[HI] = {0};
    size_t nbits = strlen(hex) * 4;
    if (nbits > MAXBITS)
        nbits = MAXBITS;
    const int pre[4] = {0, 2, 7, 9}; /* 0.5 us chips with a pulse */
    size_t off = 3;                  /* arbitrary sub-sample phase */
    for (int k = 0; k < 4; k++)
        for (int s = 0; s < CH; s++)
            hi[off + (size_t)pre[k] * CH + (size_t)s] = 1.0f;
    for (size_t i = 0; i < nbits; i++) {
        int bit = (hex_nibble(hex[i / 4]) >> (3 - i % 4)) & 1;
        size_t chip = 16 + 2 * i + (bit ? 0 : 1);
        for (int s = 0; s < CH; s++)
            hi[off + chip * CH + (size_t)s] = 1.0f;
    }
    size_t total = off + (16 + 2 * nbits) * CH + 7, n = total / 5;
    if (n > max)
        n = max;
    for (size_t i = 0; i < n; i++)
        amp[i] = (hi[5 * i] + hi[5 * i + 1] + hi[5 * i + 2] + hi[5 * i + 3] + hi[5 * i + 4]) / 5.0f;
    return n;
}
