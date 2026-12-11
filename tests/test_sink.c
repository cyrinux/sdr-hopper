/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <arpa/inet.h>
#include <netinet/in.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "rtltcp.h"
#include "sink.h"
#include "t.h"
#include "timeutil.h"

static size_t read_n(int fd, uint8_t *buf, size_t n, double timeout)
{
    size_t got = 0;
    double end = mono_now() + timeout;
    while (got < n && mono_now() < end) {
        ssize_t r = recv(fd, buf + got, n - got, MSG_DONTWAIT);
        if (r > 0)
            got += (size_t)r;
        else
            sleep_s(0.002);
    }
    return got;
}

TEST(pipe_roundtrip_and_detach)
{
    ring rg;
    ring_init(&rg, 1 << 16);
    sink s;
    CHECK_EQ(sink_start(&s, "t", &rg), 0);
    int sv[2];
    CHECK_EQ(socketpair(AF_UNIX, SOCK_STREAM, 0, sv), 0);
    sink_attach(&s, sv[0]);
    CHECK(sink_attached(&s));
    sleep_s(0.15); /* let the flush request run */
    uint8_t data[1000], back[1000];
    for (int i = 0; i < 1000; i++)
        data[i] = (uint8_t)i;
    CHECK(ring_put(&rg, data, sizeof data));
    CHECK_EQ(read_n(sv[1], back, sizeof back, 2.0), 1000);
    CHECK(memcmp(data, back, 1000) == 0);
    /* Peer closes: the writer detaches on the next write. */
    close(sv[1]);
    for (int i = 0; i < 50 && sink_attached(&s); i++) {
        ring_put(&rg, data, sizeof data);
        sleep_s(0.01);
    }
    CHECK(!sink_attached(&s));
    CHECK(atomic_load(&s.write_errors) >= 1);
    /* Detached: data is discarded, not queued. */
    ring_put(&rg, data, sizeof data);
    sleep_s(0.25);
    CHECK_EQ(ring_used(&rg), 0);
    CHECK(atomic_load(&s.bytes_discarded) >= 1000);
    sink_stop(&s);
    ring_free(&rg);
}

TEST(rtltcp_greets_and_streams)
{
    ring rg;
    ring_init(&rg, 1 << 16);
    sink s;
    sink_start(&s, "rtl433", &rg);
    rtltcp srv;
    CHECK_EQ(rtltcp_listen(&srv, &s), 0);
    CHECK(srv.port > 0);
    int c = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in a = {.sin_family = AF_INET,
                            .sin_port = htons((uint16_t)srv.port),
                            .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    CHECK_EQ(connect(c, (struct sockaddr *)&a, sizeof a), 0);
    CHECK_EQ(rtltcp_accept(&srv), 0);
    uint8_t hello[12], want[12];
    CHECK_EQ(read_n(c, hello, 12, 2.0), 12);
    rtltcp_greeting(want);
    CHECK(memcmp(hello, want, 12) == 0);
    CHECK(memcmp(hello, "RTL0\0\0\0\5\0\0\0\35", 12) == 0);
    uint8_t cmd[10] = {0x02, 0, 3, 0xa9, 0x80, 0x01, 0x19, 0xdd, 0x2e, 0x80};
    CHECK_EQ(send(c, cmd, sizeof cmd, 0), 10);
    sleep_s(0.15);
    CHECK_EQ(rtltcp_read(&srv), 0);
    CHECK_EQ(srv.commands, 2);
    uint8_t data[512] = {7}, back[512];
    ring_put(&rg, data, sizeof data);
    CHECK_EQ(read_n(c, back, sizeof back, 2.0), 512);
    CHECK_EQ(back[0], 7);
    close(c);
    sleep_s(0.05);
    CHECK_EQ(rtltcp_read(&srv), -1);
    CHECK(!sink_attached(&s));
    rtltcp_close(&srv);
    sink_stop(&s);
    ring_free(&rg);
}

int main(void)
{
    RUN(pipe_roundtrip_and_detach);
    RUN(rtltcp_greets_and_streams);
    T_DONE();
}
