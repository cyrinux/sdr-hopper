/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Minimal rtl_tcp server for exactly one local client (stock rtl_433). It
 * sends the 12-byte greeting, then the decimated CU8 stream through a sink;
 * client commands (sample rate, gain, frequency) are read and ignored. */
#ifndef SDR_HOPPER_RTLTCP_H
#define SDR_HOPPER_RTLTCP_H

#include "sink.h"

typedef struct {
    int listen_fd;
    int port;
    int client_fd; /* -1 when no client; owned by the sink once attached */
    sink *out;
    unsigned long commands;
} rtltcp;

/* Listens on 127.0.0.1:0. Returns 0 and the chosen port in s->port. */
int rtltcp_listen(rtltcp *s, sink *out);
/* Call when listen_fd is readable: accepts, greets, attaches to the sink.
 * A second client replaces the first. Returns 0 or -1. */
int rtltcp_accept(rtltcp *s);
/* Call when client_fd is readable: consumes commands. Returns -1 when the
 * client went away (the sink is then detached). */
int rtltcp_read(rtltcp *s);
void rtltcp_close(rtltcp *s);

/* Builds the 12-byte "RTL0" greeting. */
void rtltcp_greeting(unsigned char out[12]);

#endif
