/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "rtltcp.h"

#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "defaults.h"
#include "log.h"

void rtltcp_greeting(unsigned char out[12])
{
    uint32_t tuner = htonl(RTLTCP_TUNER_R820T), gains = htonl(RTLTCP_GAIN_COUNT);
    memcpy(out, "RTL0", 4);
    memcpy(out + 4, &tuner, 4);
    memcpy(out + 8, &gains, 4);
}

int rtltcp_listen(rtltcp *s, sink *out)
{
    memset(s, 0, sizeof *s);
    s->client_fd = -1;
    s->out = out;
    s->listen_fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (s->listen_fd < 0)
        return LOGE("rtl_tcp socket: %s", strerror(errno)), -1;
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t len = sizeof a;
    if (bind(s->listen_fd, (struct sockaddr *)&a, sizeof a) != 0 || listen(s->listen_fd, 2) != 0 ||
        getsockname(s->listen_fd, (struct sockaddr *)&a, &len) != 0) {
        LOGE("rtl_tcp bind/listen: %s", strerror(errno));
        close(s->listen_fd);
        s->listen_fd = -1;
        return -1;
    }
    s->port = ntohs(a.sin_port);
    return 0;
}

int rtltcp_accept(rtltcp *s)
{
    int fd = accept4(s->listen_fd, NULL, NULL, SOCK_CLOEXEC);
    if (fd < 0)
        return LOGW("rtl_tcp accept: %s", strerror(errno)), -1;
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    unsigned char hello[12];
    rtltcp_greeting(hello);
    if (send(fd, hello, sizeof hello, MSG_NOSIGNAL) != (ssize_t)sizeof hello) {
        close(fd);
        return LOGW("rtl_tcp greeting failed"), -1;
    }
    if (s->client_fd >= 0)
        LOGW("rtl_tcp: new client replaces the previous one");
    s->client_fd = fd;
    sink_attach(s->out, fd);
    LOGI("rtl_tcp client connected");
    return 0;
}

int rtltcp_read(rtltcp *s)
{
    unsigned char buf[256];
    ssize_t n = recv(s->client_fd, buf, sizeof buf, MSG_DONTWAIT);
    if (n > 0) {
        s->commands += (unsigned long)n / RTLTCP_CMD_BYTES;
        return 0;
    }
    if (n < 0 && (errno == EAGAIN || errno == EINTR))
        return 0;
    LOGI("rtl_tcp client disconnected");
    s->client_fd = -1;
    sink_detach(s->out);
    return -1;
}

void rtltcp_close(rtltcp *s)
{
    if (s->client_fd >= 0)
        sink_detach(s->out);
    s->client_fd = -1;
    if (s->listen_fd >= 0)
        close(s->listen_fd);
    s->listen_fd = -1;
}
