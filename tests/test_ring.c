/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <pthread.h>
#include <stdint.h>
#include <string.h>

#include "ring.h"
#include "t.h"

TEST(basic_wrap)
{
    ring r;
    CHECK_EQ(ring_init(&r, 100), 0);
    CHECK_EQ(r.cap, 128);
    uint8_t in[100], out[200];
    for (int i = 0; i < 100; i++)
        in[i] = (uint8_t)i;
    for (int round = 0; round < 10; round++) {
        CHECK(ring_put(&r, in, 100));
        CHECK_EQ(ring_used(&r), 100);
        CHECK_EQ(ring_space(&r), 28);
        size_t n = ring_get(&r, out, sizeof out, 0);
        CHECK_EQ(n, 100);
        CHECK(memcmp(in, out, 100) == 0);
    }
    ring_free(&r);
}

TEST(overflow_drops_whole_write)
{
    ring r;
    CHECK_EQ(ring_init(&r, 64), 0);
    uint8_t buf[40] = {1};
    CHECK(ring_put(&r, buf, 40));
    CHECK(!ring_put(&r, buf, 40));
    CHECK_EQ(ring_dropped(&r), 1);
    CHECK_EQ(ring_used(&r), 40);
    ring_discard(&r);
    CHECK_EQ(ring_used(&r), 0);
    CHECK(ring_put(&r, buf, 40));
    ring_free(&r);
}

TEST(timeout_when_empty)
{
    ring r;
    CHECK_EQ(ring_init(&r, 64), 0);
    uint8_t out[8];
    CHECK_EQ(ring_get(&r, out, 8, 20), 0);
    CHECK_EQ(ring_get(&r, out, 8, 0), 0);
    ring_free(&r);
    ring_free(&r); /* idempotent */
}

typedef struct {
    ring *r;
    size_t total;
    uint64_t sum;
} consumer_arg;

static void *consumer(void *p)
{
    consumer_arg *a = p;
    uint8_t buf[777];
    while (a->total < 1000000) {
        size_t n = ring_get(a->r, buf, sizeof buf, 100);
        for (size_t i = 0; i < n; i++)
            a->sum += buf[i];
        a->total += n;
    }
    return NULL;
}

TEST(threaded_stream)
{
    ring r;
    CHECK_EQ(ring_init(&r, 4096), 0);
    consumer_arg a = {.r = &r};
    pthread_t th;
    pthread_create(&th, NULL, consumer, &a);
    uint8_t chunk[1000];
    uint64_t sum = 0;
    for (int i = 0; i < 1000; i++) {
        for (int k = 0; k < 1000; k++)
            chunk[k] = (uint8_t)(i * 7 + k);
        while (!ring_put(&r, chunk, sizeof chunk))
            ;
        for (int k = 0; k < 1000; k++)
            sum += chunk[k];
    }
    pthread_join(th, NULL);
    CHECK_EQ(a.total, 1000000);
    CHECK_EQ(a.sum, sum);
    ring_free(&r);
}

int main(void)
{
    RUN(basic_wrap);
    RUN(overflow_drops_whole_write);
    RUN(timeout_when_empty);
    RUN(threaded_stream);
    T_DONE();
}
