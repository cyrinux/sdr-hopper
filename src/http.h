/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Tiny HTTP/1.0 server for /status, /healthz and readsb's JSON files. It
 * runs on its own thread and serves a snapshot the control loop publishes,
 * so a slow or hostile client can never stall the control loop. */
#ifndef SDR_HOPPER_HTTP_H
#define SDR_HOPPER_HTTP_H

#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>

#include "defaults.h"

#define HTTP_MAX_CLIENTS 8

typedef struct {
    int listen_fd;
    int wake[2]; /* self-pipe to stop the thread */
    int clients[HTTP_MAX_CLIENTS];
    double since[HTTP_MAX_CLIENTS];
    char json_dir[CFG_PATH];
    char cors[CFG_STR];
    pthread_t thread;
    bool running;
    pthread_mutex_t mu;
    char *status; /* published JSON, guarded by mu */
    _Atomic int healthy;
} http_server;

/* Callbacks used by http_route (the thread uses the published snapshot). */
typedef struct {
    char *(*status)(void *ctx); /* malloc'd JSON */
    bool (*healthy)(void *ctx);
    void *ctx;
} http_handlers;

/* Binds bind:port and starts the server thread. 0 or -1. */
int http_start(http_server *h, const char *bind_addr, int port, const char *json_dir,
               const char *cors_origin);
/* Replaces the published status (copied) and health flag. */
void http_publish(http_server *h, const char *status_json, bool healthy);
/* Stops the thread and closes every socket. Safe on a server never started. */
void http_close(http_server *h);

/* Exposed for tests: maps a request line to a status code and body. */
int http_route(const char *request, const char *json_dir, const http_handlers *cb, char **body,
               const char **ctype);
/* Exposed for tests: the response header for a body of blen bytes. */
int http_header(char *out, size_t cap, int code, const char *ctype, size_t blen, const char *cors);

#endif
