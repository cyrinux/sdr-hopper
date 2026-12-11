/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "sink.h"

#include <errno.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

#include "log.h"

#define SINK_CHUNK (1 << 16)
#define SINK_WAIT_MS 100

/* Writer side: close a retired descriptor, then claim the current one. */
static int claim_fd(sink *s)
{
    pthread_mutex_lock(&s->mu);
    if (s->retired >= 0 && s->retired != s->in_use) {
        close(s->retired);
        s->retired = -1;
    }
    s->in_use = s->failed ? -1 : s->fd;
    pthread_mutex_unlock(&s->mu);
    return s->in_use;
}

/* Writer side: release the descriptor; on error detach it. */
static void release_fd(sink *s, int fd, bool failed)
{
    pthread_mutex_lock(&s->mu);
    s->in_use = -1;
    if (s->retired == fd) {
        close(fd);
        s->retired = -1;
    } else if (failed && s->fd == fd) {
        /* The control thread still holds this number (rtl_tcp client,
         * readsb stdin): never close it here, or it could be reused under
         * its feet. Shut it down and let sink_detach close it. */
        shutdown(fd, SHUT_RDWR);
        s->failed = true;
    }
    pthread_mutex_unlock(&s->mu);
}

static ssize_t write_all(int fd, const uint8_t *p, size_t n)
{
    struct stat st;
    bool sock = fstat(fd, &st) == 0 && S_ISSOCK(st.st_mode);
    size_t done = 0;
    while (done < n) {
        ssize_t w =
            sock ? send(fd, p + done, n - done, MSG_NOSIGNAL) : write(fd, p + done, n - done);
        if (w < 0 && errno == EINTR)
            continue;
        if (w <= 0)
            return -1;
        done += (size_t)w;
    }
    return (ssize_t)done;
}

static void *writer(void *p)
{
    sink *s = p;
    static _Thread_local uint8_t buf[SINK_CHUNK];
    while (!atomic_load(&s->stop)) {
        if (atomic_exchange(&s->flush, false))
            ring_discard(s->rg);
        size_t n = ring_get(s->rg, buf, sizeof buf, SINK_WAIT_MS);
        int fd = claim_fd(s);
        if (n == 0 || fd < 0) {
            atomic_fetch_add(&s->bytes_discarded, n);
            release_fd(s, fd, false);
            continue;
        }
        bool failed = write_all(fd, buf, n) < 0;
        if (failed) {
            LOGW("%s: write failed (%s), detaching", s->name, strerror(errno));
            atomic_fetch_add(&s->write_errors, 1);
        } else {
            atomic_fetch_add(&s->bytes_written, n);
        }
        release_fd(s, fd, failed);
    }
    return NULL;
}

int sink_start(sink *s, const char *name, ring *rg)
{
    memset(s, 0, sizeof *s);
    s->name = name;
    s->rg = rg;
    s->fd = -1;
    s->in_use = -1;
    s->retired = -1;
    if (pthread_mutex_init(&s->mu, NULL) != 0)
        return -1;
    if (pthread_create(&s->thread, NULL, writer, s) != 0) {
        pthread_mutex_destroy(&s->mu);
        return -1;
    }
    return 0;
}

void sink_stop(sink *s)
{
    atomic_store(&s->stop, true);
    sink_detach(s);
    pthread_join(s->thread, NULL);
    if (s->retired >= 0)
        close(s->retired);
    pthread_mutex_destroy(&s->mu);
}

/* Caller holds mu. A descriptor in use by the writer is shut down (to wake a
 * blocked send) and closed by the writer; otherwise it is closed here. */
static void retire_locked(sink *s)
{
    if (s->fd < 0)
        return;
    if (s->fd == s->in_use) {
        shutdown(s->fd, SHUT_RDWR);
        if (s->retired >= 0 && s->retired != s->in_use)
            close(s->retired);
        s->retired = s->fd;
    } else {
        close(s->fd);
    }
    s->fd = -1;
    s->failed = false;
}

void sink_attach(sink *s, int fd)
{
    pthread_mutex_lock(&s->mu);
    retire_locked(s);
    s->fd = fd;
    s->failed = false;
    atomic_store(&s->flush, true);
    pthread_mutex_unlock(&s->mu);
}

void sink_detach(sink *s)
{
    pthread_mutex_lock(&s->mu);
    retire_locked(s);
    pthread_mutex_unlock(&s->mu);
}

bool sink_attached(sink *s)
{
    pthread_mutex_lock(&s->mu);
    bool a = s->fd >= 0 && !s->failed;
    pthread_mutex_unlock(&s->mu);
    return a;
}
