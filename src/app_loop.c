/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Main loop: signals, 10 ms scheduler tick, child pipes, sockets. */
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/signalfd.h>
#include <sys/wait.h>
#include <unistd.h>

#include "app.h"
#include "log.h"
#include "timeutil.h"

#define MAX_PFD 32

typedef enum {
    FD_SIG,
    FD_TIMER,
    FD_EVENTS,
    FD_ERR_READSB,
    FD_ERR_RTL433,
    FD_TCP_LISTEN,
    FD_TCP_CLIENT
} fd_kind;

#define STREAM_STALL_S 5.0 /* no USB buffer for this long: the dongle is gone */
#define HTTP_EVERY_S 1.0

static void on_line(const char *line, void *ctx)
{
    app *a = ctx;
    double z = mono_now();
    rtl_event ev;
    a->lines++;
    if (event_parse(line, &ev) != 0)
        return;
    int dev = event_match(&ev, a->cfg.track, a->cfg.n_track);
    if (dev < 0) {
        a->other_events++;
        return;
    }
    a->decodes[dev]++;
    a->last_decode[dev] = z;
    LOGD("decode %s/%lld at %+.3f s from prediction", ev.model, ev.id, z - a->sch.trk[dev].phi);
    a->sch = sched_on_event(a->sch, dev, z);
}

static void read_events(app *a)
{
    char buf[8192];
    ssize_t n;
    while ((n = read(a->rtl433.stdout_fd, buf, sizeof buf)) > 0)
        line_feed(&a->out_lines, buf, (size_t)n, on_line, a);
}

static void spawn_readsb(app *a, double now)
{
    if (child_spawn(&a->readsb, now) != 0)
        return;
    if (fcntl(a->readsb.stdin_fd, F_SETPIPE_SZ, READSB_PIPE_BYTES) < 0)
        LOGD("cannot enlarge the readsb pipe: %s", strerror(errno));
    sink_attach(&a->s1090, a->readsb.stdin_fd);
    a->readsb.stdin_fd = -1; /* owned by the sink now */
    router_reset_clock(&a->rt, now);
}

static void spawn_children(app *a, double now)
{
    if (a->cfg.readsb.enabled && child_due(&a->readsb, now))
        spawn_readsb(a, now);
    if (child_due(&a->rtl433, now) && child_spawn(&a->rtl433, now) == 0)
        a->out_lines.len = 0;
}

static void reap(app *a, double now)
{
    int status;
    pid_t pid;
    while ((pid = waitpid(-1, &status, WNOHANG)) > 0) {
        child *c = pid == a->readsb.pid ? &a->readsb : pid == a->rtl433.pid ? &a->rtl433 : NULL;
        if (!c)
            continue;
        if (c == &a->readsb)
            sink_detach(&a->s1090);
        if (!child_exited(c, status, now)) {
            LOGE("%s failed %d times in a row, giving up", c->name, CHILD_MAX_FAILS);
            a->stop = true;
            a->exit_code = 1;
        }
    }
}

static void on_signal(app *a, double now)
{
    struct signalfd_siginfo si;
    while (read(a->sig_fd, &si, sizeof si) == (ssize_t)sizeof si) {
        if (si.ssi_signo == SIGCHLD)
            reap(a, now);
        else if (si.ssi_signo == SIGHUP)
            app_save_state(a, false);
        else {
            LOGI("signal %u: stopping", si.ssi_signo);
            a->stop = true;
        }
    }
}

static void apply_override(app *a, int mode, double now)
{
    if (mode < 0 || (run_mode)mode == a->sch.override)
        return;
    LOGI("mode override: %s", run_mode_name((run_mode)mode));
    a->sch = sched_set_override(a->sch, (run_mode)mode, now);
    router_set_hopping(&a->rt, mode == MODE_AUTO);
}

static void publish_status(app *a)
{
    char *json = app_status_json(a);
    mqtt_publish_status(a->mqtt, json);
    free(json);
}

static void publish_http(app *a)
{
    if (!a->http.running)
        return;
    char *json = app_status_json(a);
    http_publish(&a->http, json, app_healthy(a));
    free(json);
}

/* A radio that stops delivering buffers (unplugged, USB error, end of a
 * replayed file) ends the process with status 2 so a supervisor restarts it. */
static void check_stream(app *a, double now)
{
    double idle = app_stream_idle(a, now);
    if (idle >= STREAM_STALL_S && !a->stop) {
        LOGE("radio stream ended: no buffer for %.1f s, exiting", idle);
        a->stop = true;
        a->exit_code = 2;
    }
}

static void on_tick(app *a, double now)
{
    uint64_t expirations;
    while (read(a->timer_fd, &expirations, sizeof expirations) > 0)
        ;
    apply_override(a, mqtt_take_override(a->mqtt), now);
    tuner_status ts = tuner_get(&a->tun);
    a->sch = sched_set_t_switch(a->sch, ts.t_switch);
    a->sch = sched_tick(a->sch, now);
    tuner_request(&a->tun, sched_want(&a->sch, now).b);
    if (a->sch.mode != a->last_mode) {
        LOGI("mode %s -> %s", sched_mode_name(a->last_mode), sched_mode_name(a->sch.mode));
        a->last_mode = a->sch.mode;
        a->next_status = now;
    }
    spawn_children(a, now);
    if (now >= a->next_status) {
        app_duty_sample(a, now);
        publish_status(a);
        a->next_status = now + STATUS_EVERY_S;
    }
    if (now >= a->next_save) {
        app_save_state(a, false);
        a->next_save = now + STATE_SAVE_EVERY_S;
    }
    if (now >= a->next_http) {
        publish_http(a);
        a->next_http = now + HTTP_EVERY_S;
    }
    check_stream(a, now);
}

static void add(struct pollfd *p, fd_kind *k, int *n, int fd, fd_kind kind)
{
    if (fd < 0 || *n >= MAX_PFD)
        return;
    p[*n] = (struct pollfd){.fd = fd, .events = POLLIN};
    k[(*n)++] = kind;
}

static int collect(app *a, struct pollfd *p, fd_kind *k)
{
    int n = 0;
    add(p, k, &n, a->sig_fd, FD_SIG);
    add(p, k, &n, a->timer_fd, FD_TIMER);
    add(p, k, &n, a->rtl433.stdout_fd, FD_EVENTS);
    add(p, k, &n, a->readsb.stderr_fd, FD_ERR_READSB);
    add(p, k, &n, a->rtl433.stderr_fd, FD_ERR_RTL433);
    add(p, k, &n, a->tcp.listen_fd, FD_TCP_LISTEN);
    if (a->tcp.client_fd >= 0 && !sink_attached(&a->s433)) {
        sink_detach(&a->s433); /* the writer failed on it; close it here */
        a->tcp.client_fd = -1;
    }
    add(p, k, &n, a->tcp.client_fd, FD_TCP_CLIENT);
    return n;
}

static void dispatch(app *a, fd_kind kind, double now)
{
    switch (kind) {
    case FD_SIG: on_signal(a, now); break;
    case FD_TIMER: on_tick(a, now); break;
    case FD_EVENTS: read_events(a); break;
    case FD_ERR_READSB: child_pump_stderr(&a->readsb); break;
    case FD_ERR_RTL433: child_pump_stderr(&a->rtl433); break;
    case FD_TCP_LISTEN: rtltcp_accept(&a->tcp); break;
    case FD_TCP_CLIENT: rtltcp_read(&a->tcp); break;
    }
}

int app_run(app *a)
{
    struct pollfd p[MAX_PFD];
    fd_kind k[MAX_PFD];
    spawn_children(a, mono_now());
    while (!a->stop) {
        int n = collect(a, p, k);
        int rc = poll(p, (nfds_t)n, 1000);
        if (rc < 0 && errno != EINTR)
            return LOGE("poll: %s", strerror(errno)), 1;
        double now = mono_now();
        for (int i = 0; i < n && !a->stop; i++)
            if (p[i].revents & (POLLIN | POLLHUP | POLLERR))
                dispatch(a, k[i], now);
    }
    return a->exit_code;
}
