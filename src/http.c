/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "http.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "log.h"

#define HTTP_MAX_FILE (8 << 20)
#define HTTP_IDLE_S 2.0

int http_listen(http_server *h, int port, const char *json_dir)
{
    memset(h, 0, sizeof *h);
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
        h->clients[i] = -1;
    snprintf(h->json_dir, sizeof h->json_dir, "%s", json_dir);
    h->listen_fd = socket(AF_INET6, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    int one = 1, zero = 0;
    struct sockaddr_in6 a = {
        .sin6_family = AF_INET6, .sin6_port = htons((uint16_t)port), .sin6_addr = in6addr_any};
    if (h->listen_fd < 0 ||
        setsockopt(h->listen_fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one) != 0 ||
        setsockopt(h->listen_fd, IPPROTO_IPV6, IPV6_V6ONLY, &zero, sizeof zero) != 0 ||
        bind(h->listen_fd, (struct sockaddr *)&a, sizeof a) != 0 || listen(h->listen_fd, 8) != 0) {
        LOGE("http: cannot listen on port %d: %s", port, strerror(errno));
        if (h->listen_fd >= 0)
            close(h->listen_fd);
        h->listen_fd = -1;
        return -1;
    }
    LOGI("http: listening on port %d", port);
    return 0;
}

void http_close(http_server *h)
{
    if (h->listen_fd < 0)
        return;
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
        if (h->clients[i] >= 0)
            close(h->clients[i]);
    if (h->listen_fd >= 0)
        close(h->listen_fd);
    h->listen_fd = -1;
}

int http_poll_fds(const http_server *h, struct pollfd *pfd, int max)
{
    int n = 0;
    if (h->listen_fd >= 0 && n < max)
        pfd[n++] = (struct pollfd){.fd = h->listen_fd, .events = POLLIN};
    for (int i = 0; i < HTTP_MAX_CLIENTS && n < max; i++)
        if (h->clients[i] >= 0)
            pfd[n++] = (struct pollfd){.fd = h->clients[i], .events = POLLIN};
    return n;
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
        return *body ? 200 : 500;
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

static void respond(int fd, int code, const char *ctype, const char *body)
{
    const char *reason = code == 200   ? "OK"
                         : code == 404 ? "Not Found"
                         : code == 503 ? "Service Unavailable"
                                       : "Error";
    char head[256];
    size_t blen = body ? strlen(body) : 0;
    int n = snprintf(head, sizeof head,
                     "HTTP/1.0 %d %s\r\nContent-Type: %s\r\nContent-Length: %zu\r\n"
                     "Cache-Control: no-cache\r\nAccess-Control-Allow-Origin: *\r\n"
                     "Connection: close\r\n\r\n",
                     code, reason, ctype, blen);
    int flags = fcntl(fd, F_GETFL);
    fcntl(fd, F_SETFL, flags & ~O_NONBLOCK);
    struct timeval tv = {1, 0};
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof tv);
    if (send(fd, head, (size_t)n, MSG_NOSIGNAL) == n && blen)
        (void)send(fd, body, blen, MSG_NOSIGNAL);
}

static void accept_one(http_server *h, double now)
{
    int fd = accept4(h->listen_fd, NULL, NULL, SOCK_CLOEXEC | SOCK_NONBLOCK);
    if (fd < 0)
        return;
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++) {
        if (h->clients[i] < 0) {
            h->clients[i] = fd;
            h->since[i] = now;
            return;
        }
    }
    close(fd); /* too many clients */
}

static void serve(http_server *h, int i, const http_handlers *cb)
{
    char req[2048];
    ssize_t n = recv(h->clients[i], req, sizeof req - 1, 0);
    if (n < 0 && (errno == EAGAIN || errno == EINTR))
        return;
    if (n > 0) {
        req[n] = '\0';
        char *body = NULL;
        const char *ctype = "text/plain";
        int code = http_route(req, h->json_dir, cb, &body, &ctype);
        respond(h->clients[i], code, ctype, body);
        free(body);
    }
    close(h->clients[i]);
    h->clients[i] = -1;
}

void http_on_ready(http_server *h, int fd, const http_handlers *cb, double now)
{
    if (fd == h->listen_fd) {
        accept_one(h, now);
        return;
    }
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++)
        if (h->clients[i] == fd)
            serve(h, i, cb);
}

void http_reap(http_server *h, double now)
{
    for (int i = 0; i < HTTP_MAX_CLIENTS; i++) {
        if (h->clients[i] >= 0 && now - h->since[i] > HTTP_IDLE_S) {
            close(h->clients[i]);
            h->clients[i] = -1;
        }
    }
}
