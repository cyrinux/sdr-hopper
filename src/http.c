/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "http.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "log.h"
#include "timeutil.h"

#define HTTP_MAX_FILE (8 << 20)
#define HTTP_IDLE_S 2.0 /* request must arrive within this */
#define HTTP_SEND_S 2.0 /* whole response must be accepted within this */
#define HTTP_POLL_MS 200

static int bind_socket(const char *addr, int port)
{
    struct sockaddr_storage ss;
    socklen_t len;
    memset(&ss, 0, sizeof ss);
    struct sockaddr_in *a4 = (struct sockaddr_in *)&ss;
    struct sockaddr_in6 *a6 = (struct sockaddr_in6 *)&ss;
    if (inet_pton(AF_INET, addr, &a4->sin_addr) == 1) {
        a4->sin_family = AF_INET;
        a4->sin_port = htons((uint16_t)port);
        len = sizeof *a4;
    } else if (inet_pton(AF_INET6, addr, &a6->sin6_addr) == 1) {
        a6->sin6_family = AF_INET6;
        a6->sin6_port = htons((uint16_t)port);
        len = sizeof *a6;
    } else {
        errno = EINVAL;
        return -1;
    }
    int fd = socket(ss.ss_family, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    int one = 1;
    if (fd < 0 || setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one) != 0 ||
        bind(fd, (struct sockaddr *)&ss, len) != 0 || listen(fd, 16) != 0) {
        int e = errno;
        if (fd >= 0)
            close(fd);
        errno = e;
        return -1;
    }
    return fd;
}

static char *read_file(const char *path)
{
    FILE *f = fopen(path, "rb");
    if (!f)
        return NULL;
    char *buf = malloc(HTTP_MAX_FILE + 1);
    size_t n = buf ? fread(buf, 1, HTTP_MAX_FILE, f) : 0;
    fclose(f);
    if (buf)
        buf[n] = '\0';
    return buf;
}

int http_route(const char *req, const char *json_dir, const http_handlers *cb, char **body,
               const char **ctype)
{
    char method[8] = "", path[128] = "";
    *ctype = "application/json";
    *body = NULL;
    if (sscanf(req, "%7s %127s", method, path) != 2 || strcmp(method, "GET") != 0)
        return 405;
    if (strcmp(path, "/status") == 0) {
        *body = cb->status(cb->ctx);
        return *body ? 200 : 503;
    }
    if (strcmp(path, "/healthz") == 0) {
        *ctype = "text/plain";
        bool ok = cb->healthy(cb->ctx);
        *body = strdup(ok ? "ok\n" : "unhealthy\n");
        return ok ? 200 : 503;
    }
    static const char *const files[] = {"aircraft.json", "receiver.json", "stats.json"};
    for (size_t i = 0; i < sizeof files / sizeof files[0]; i++) {
        char want[64], fp[CFG_PATH + 64];
        snprintf(want, sizeof want, "/data/%s", files[i]);
        if (strcmp(path, want) != 0)
            continue;
        snprintf(fp, sizeof fp, "%s/%s", json_dir, files[i]);
        *body = read_file(fp);
        return *body ? 200 : 404;
    }
    return 404;
}

int http_header(char *out, size_t cap, int code, const char *ctype, size_t blen, const char *cors)
{
    const char *reason = code == 200   ? "OK"
                         : code == 404 ? "Not Found"
                         : code == 405 ? "Method Not Allowed"
                         : code == 503 ? "Service Unavailable"
                                       : "Error";
    char extra[CFG_STR + 40] = "";
    if (cors && cors[0])
        snprintf(extra, sizeof extra, "Access-Control-Allow-Origin: %s\r\n", cors);
    return snprintf(out, cap,
                    "HTTP/1.0 %d %s\r\nContent-Type: %s\r\nContent-Length: %zu\r\n"
                    "Cache-Control: no-cache\r\n%sConnection: close\r\n\r\n",
                    code, reason, ctype, blen, extra);
}

/* Sends everything or gives up at the deadline; the socket is non-blocking. */
static void send_all(int fd, const char *p, size_t n, double deadline)
{
    while (n > 0) {
        ssize_t w = send(fd, p, n, MSG_NOSIGNAL);
        if (w > 0) {
            p += w;
            n -= (size_t)w;
            continue;
        }
        if (w < 0 && errno != EAGAIN && errno != EINTR)
            return;
        double left = deadline - mono_now();
        if (left <= 0)
            return;
        struct pollfd pf = {.fd = fd, .events = POLLOUT};
        (void)poll(&pf, 1, (int)(left * 1000) + 1);
    }
}

static char *snap_status(void *ctx)
{
    http_server *h = ctx;
    pthread_mutex_lock(&h->mu);
    char *s = h->status ? strdup(h->status) : NULL;
    pthread_mutex_unlock(&h->mu);
    return s;
}

static bool snap_healthy(void *ctx)
{
    http_server *h = ctx;
    return atomic_load(&h->healthy) != 0;
}

static void drop(http_server *h, int i)
{
    close(h->clients[i]);
    h->clients[i] = -1;
}

static void serve(http_server *h, int i)
{
    char req[2048];
    ssize_t n = recv(h->clients[i], req, sizeof req - 1, 0);
    if (n < 0 && (errno == EAGAIN || errno == EINTR))
        return;
    if (n > 0) {
        req[n] = '\0';
        http_handlers cb = {snap_status, snap_healthy, h};
        char *body = NULL, head[512];
        const char *ctype = "text/plain";
        int code = http_route(req, h->json_dir, &cb, &body, &ctype);
        size_t blen = body ? strlen(body) : 0;
        int hl = http_header(head, sizeof head, code, ctype, blen, h->cors);
        double deadline = mono_now() + HTTP_SEND_S;
        send_all(h->clients[i], head, (size_t)hl, deadline);
        if (blen)
            send_all(h->clients[i], body, blen, deadline);
        free(body);
    }
    drop(h, i);
}

static void accept_one(http_server *h, double now)
{
    int fd = accept4(h->listen_fd, NULL, NULL, SOCK_CLOEXEC | SOCK_NONBLOCK);
    if (fd < 0)
        return; /* EMFILE and friends: retried on the next poll */
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++) {
        if (h->clients[i] < 0) {
            h->clients[i] = fd;
            h->since[i] = now;
            return;
        }
    }
    close(fd); /* too many clients */
}

static void *run(void *p)
{
    http_server *h = p;
    for (;;) {
        struct pollfd pf[HTTP_MAX_CLIENTS + 2];
        int idx[HTTP_MAX_CLIENTS + 2], n = 0;
        pf[n] = (struct pollfd){.fd = h->wake[0], .events = POLLIN};
        idx[n++] = -2;
        pf[n] = (struct pollfd){.fd = h->listen_fd, .events = POLLIN};
        idx[n++] = -1;
        for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
            if (h->clients[i] >= 0) {
                pf[n] = (struct pollfd){.fd = h->clients[i], .events = POLLIN};
                idx[n++] = i;
            }
        if (poll(pf, (nfds_t)n, HTTP_POLL_MS) < 0 && errno != EINTR)
            break;
        if (pf[0].revents)
            break;
        double now = mono_now();
        for (int k = 1; k < n; k++) {
            if (!(pf[k].revents & (POLLIN | POLLHUP | POLLERR)))
                continue;
            if (idx[k] < 0)
                accept_one(h, now);
            else
                serve(h, idx[k]);
        }
        for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
            if (h->clients[i] >= 0 && now - h->since[i] > HTTP_IDLE_S)
                drop(h, i);
    }
    return NULL;
}

int http_start(http_server *h, const char *bind_addr, int port, const char *json_dir,
               const char *cors_origin)
{
    memset(h, 0, sizeof *h);
    h->listen_fd = h->wake[0] = h->wake[1] = -1;
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
        h->clients[i] = -1;
    snprintf(h->json_dir, sizeof h->json_dir, "%s", json_dir);
    snprintf(h->cors, sizeof h->cors, "%s", cors_origin ? cors_origin : "");
    pthread_mutex_init(&h->mu, NULL);
    h->listen_fd = bind_socket(bind_addr, port);
    if (h->listen_fd < 0) {
        LOGE("http: cannot listen on %s port %d: %s", bind_addr, port, strerror(errno));
        return -1;
    }
    if (pipe2(h->wake, O_CLOEXEC) != 0 || pthread_create(&h->thread, NULL, run, h) != 0) {
        LOGE("http: cannot start the server thread");
        http_close(h);
        return -1;
    }
    h->running = true;
    LOGI("http: listening on %s port %d", bind_addr, port);
    return 0;
}

void http_publish(http_server *h, const char *status_json, bool healthy)
{
    char *copy = status_json ? strdup(status_json) : NULL;
    pthread_mutex_lock(&h->mu);
    char *old = h->status;
    h->status = copy;
    pthread_mutex_unlock(&h->mu);
    free(old);
    atomic_store(&h->healthy, healthy ? 1 : 0);
}

void http_close(http_server *h)
{
    if (h->running) {
        (void)!write(h->wake[1], "x", 1);
        pthread_join(h->thread, NULL);
        h->running = false;
    }
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
        if (h->clients[i] >= 0)
            drop(h, i);
    int *fds[] = {&h->listen_fd, &h->wake[0], &h->wake[1]};
    for (size_t i = 0; i < 3; i++)
        if (*fds[i] >= 0) {
            close(*fds[i]);
            *fds[i] = -1;
        }
    free(h->status);
    h->status = NULL;
}
