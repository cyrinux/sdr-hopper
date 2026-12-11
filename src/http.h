/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Tiny HTTP/1.0 server for /status, /healthz and readsb's JSON files. */
#ifndef SDR_HOPPER_HTTP_H
#define SDR_HOPPER_HTTP_H

#include <poll.h>
#include <stdbool.h>

#include "defaults.h"

#define HTTP_MAX_CLIENTS 8

typedef struct {
    int listen_fd;
    int clients[HTTP_MAX_CLIENTS];
    double since[HTTP_MAX_CLIENTS];
    char json_dir[CFG_PATH];
} http_server;

/* Callbacks filled by the app. */
typedef struct {
    char *(*status)(void *ctx); /* malloc'd JSON */
    bool (*healthy)(void *ctx);
    void *ctx;
} http_handlers;

int http_listen(http_server *h, int port, const char *json_dir);
void http_close(http_server *h);
/* Adds the listening socket and clients to pfd; returns the count added. */
int http_poll_fds(const http_server *h, struct pollfd *pfd, int max);
/* Handles readiness for any fd it owns. */
void http_on_ready(http_server *h, int fd, const http_handlers *cb, double now);
/* Drops clients idle for more than 2 s. */
void http_reap(http_server *h, double now);

/* Exposed for tests: maps a request line to a status code and body. */
int http_route(const char *request, const char *json_dir, const http_handlers *cb, char **body,
               const char **ctype);

#endif
