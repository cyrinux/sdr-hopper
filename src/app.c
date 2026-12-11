/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "app.h"

#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/signalfd.h>
#include <sys/stat.h>
#include <sys/timerfd.h>
#include <unistd.h>

#include "log.h"
#include "state.h"
#include "timeutil.h"

#define TICK_NS 10000000L /* scheduler tick: 10 ms */

int app_build_readsb(child *ch, const config *c)
{
    const readsb_cfg *r = &c->readsb;
    int rc = 0;
    child_init(ch, "readsb", true, false);
    const char *fixed[] = {"--device-type", "ifile", "--ifile", "-", "--iformat", "UC8", "--net"};
    rc |= child_arg(ch, r->path);
    for (size_t i = 0; i < sizeof fixed / sizeof fixed[0]; i++)
        rc |= child_arg(ch, fixed[i]);
    rc |= child_arg(ch, "--net-bo-port");
    rc |= child_argf(ch, "%d", r->beast_port);
    rc |= child_arg(ch, "--write-json");
    rc |= child_arg(ch, r->json_dir);
    rc |= child_arg(ch, "--write-json-every");
    rc |= child_arg(ch, "1");
    if (r->has_position) {
        rc |= child_arg(ch, "--lat");
        rc |= child_argf(ch, "%.6f", r->lat);
        rc |= child_arg(ch, "--lon");
        rc |= child_argf(ch, "%.6f", r->lon);
    }
    rc |= child_arg(ch, "--quiet");
    for (int i = 0; i < r->n_extra; i++)
        rc |= child_arg(ch, r->extra_args[i]);
    return rc ? -1 : 0;
}

static int add_mqtt_output(child *ch, const config *c)
{
    const mqtt_cfg *m = &c->mqtt;
    int rc = 0;
    if (!m->host[0])
        return 0;
    rc |= child_arg(ch, "-F");
    if (c->rtl433.mqtt_base[0])
        rc |=
            child_argf(ch, "mqtt://%s:%d,retain=0,base=%s", m->host, m->port, c->rtl433.mqtt_base);
    else
        rc |= child_argf(ch, "mqtt://%s:%d,retain=0", m->host, m->port);
    /* Credentials go through the environment, never the command line. */
    if (m->username[0])
        rc |= child_env(ch, "MQTT_USERNAME", m->username);
    if (m->password[0])
        rc |= child_env(ch, "MQTT_PASSWORD", m->password);
    return rc;
}

int app_build_rtl433(child *ch, const config *c, int port)
{
    const rtl433_cfg *r = &c->rtl433;
    int rc = 0;
    child_init(ch, "rtl_433", false, true);
    rc |= child_arg(ch, r->path);
    rc |= child_arg(ch, "-d");
    rc |= child_argf(ch, "rtl_tcp:127.0.0.1:%d", port);
    rc |= child_arg(ch, "-f");
    rc |= child_argf(ch, "%u", c->radio.freq_433);
    rc |= child_arg(ch, "-s");
    rc |= child_arg(ch, RTL433_RATE_ARG);
    rc |= child_arg(ch, "-b");
    rc |= child_argf(ch, "%d", RTL433_BLOCK_BYTES);
    for (int i = 0; i < r->n_protocols; i++) {
        rc |= child_arg(ch, "-R");
        rc |= child_argf(ch, "%d", r->protocols[i]);
    }
    rc |= child_arg(ch, "-C");
    rc |= child_arg(ch, r->convert);
    rc |= add_mqtt_output(ch, c);
    rc |= child_arg(ch, "-F");
    rc |= child_arg(ch, "json");
    for (int i = 0; i < r->n_extra; i++)
        rc |= child_arg(ch, r->extra_args[i]);
    return rc ? -1 : 0;
}

static void on_usb(const uint8_t *buf, size_t len, void *ctx)
{
    app *a = ctx;
    router_process(&a->rt, buf, len, mono_now());
}

static int setup_fds(app *a)
{
    sigset_t m;
    sigemptyset(&m);
    sigaddset(&m, SIGTERM);
    sigaddset(&m, SIGINT);
    sigaddset(&m, SIGCHLD);
    sigaddset(&m, SIGHUP);
    if (pthread_sigmask(SIG_BLOCK, &m, NULL) != 0)
        return -1;
    signal(SIGPIPE, SIG_IGN);
    a->sig_fd = signalfd(-1, &m, SFD_CLOEXEC | SFD_NONBLOCK);
    a->timer_fd = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC | TFD_NONBLOCK);
    struct itimerspec its = {{0, TICK_NS}, {0, TICK_NS}};
    if (a->sig_fd < 0 || a->timer_fd < 0 || timerfd_settime(a->timer_fd, 0, &its, NULL) != 0)
        return LOGE("signalfd/timerfd: %s", strerror(errno)), -1;
    return 0;
}

static int setup_pipeline(app *a)
{
    const config *c = &a->cfg;
    bool with_readsb = c->readsb.enabled;
    if ((with_readsb && ring_init(&a->r1090, READSB_RING_BYTES) != 0) ||
        ring_init(&a->r433, RTL433_RING_BYTES) != 0)
        return LOGE("out of memory for rings"), -1;
    if (router_init(&a->rt, c, with_readsb ? &a->r1090 : NULL, &a->r433) != 0)
        return -1;
    router_set_hopping(&a->rt, c->mode == MODE_AUTO);
    if ((with_readsb && sink_start(&a->s1090, "readsb", &a->r1090) != 0) ||
        sink_start(&a->s433, "rtl_433", &a->r433) != 0)
        return LOGE("cannot start writer threads"), -1;
    if (rtltcp_listen(&a->tcp, &a->s433) != 0)
        return -1;
    if (with_readsb) {
        if (mkdir(c->readsb.json_dir, 0755) != 0 && errno != EEXIST)
            LOGW("cannot create %s: %s", c->readsb.json_dir, strerror(errno));
        if (app_build_readsb(&a->readsb, c) != 0)
            return LOGE("readsb command line too long"), -1;
    }
    if (app_build_rtl433(&a->rtl433, c, a->tcp.port) != 0)
        return LOGE("rtl_433 command line too long"), -1;
    return 0;
}

static int setup_radio(app *a, const char *spec)
{
    char err[256];
    a->radio = radio_open(spec, &a->cfg.radio, err, sizeof err);
    if (!a->radio)
        return LOGE("radio: %s", err), -1;
    band first = sched_want(&a->sch, mono_now()).b;
    if (radio_tune(a->radio, first) != 0)
        return LOGE("radio: initial tuning failed"), -1;
    if (radio_start(a->radio, on_usb, a) != 0)
        return LOGE("radio: cannot start streaming"), -1;
    a->radio_started = true;
    if (tuner_start(&a->tun, a->radio, &a->rt, a->cfg.radio.settle_buffers, first) != 0)
        return LOGE("cannot start the tuner thread"), -1;
    a->tuner_started = true;
    return 0;
}

static void restore_state(app *a, double now)
{
    saved_state st;
    if (state_load(a->cfg.state_file, &st) == 0)
        a->sch = state_apply(a->sch, &st, &a->cfg, now, wall_now());
}

int app_init(app *a, const config *c, const char *radio_spec)
{
    memset(a, 0, sizeof *a);
    a->cfg = *c;
    a->sig_fd = a->timer_fd = -1;
    a->http.listen_fd = a->http.wake[0] = a->http.wake[1] = -1;
    double now = mono_now();
    a->started = now;
    for (int i = 0; i < MAX_TRACK; i++)
        a->last_decode[i] = -1;
    a->sch = sched_init(c, now);
    restore_state(a, now);
    a->last_mode = a->sch.mode;
    if (setup_fds(a) != 0 || setup_pipeline(a) != 0 || setup_radio(a, radio_spec) != 0)
        return -1;
    if (c->http_port > 0 &&
        http_start(&a->http, c->http_bind, c->http_port, c->readsb.json_dir, c->http_cors) != 0)
        return -1;
    a->mqtt = mqtt_start(c);
    a->next_status = now + 1.0;
    a->next_save = now + STATE_SAVE_EVERY_S;
    LOGI("sdr-hopper %s running: mode %s, radio %s, rtl_tcp port %d", SDRH_VERSION,
         run_mode_name(c->mode), a->radio->name, a->tcp.port);
    return 0;
}

void app_teardown(app *a)
{
    /* Decoders first, in parallel: they must not outlive us even if the
     * USB device is wedged. Their inputs close before SIGTERM. */
    rtltcp_close(&a->tcp);
    child *kids[] = {&a->rtl433, &a->readsb};
    child_stop_all(kids, 2, CHILD_STOP_GRACE_S);
    if (a->tuner_started)
        tuner_stop(&a->tun);
    if (a->radio) {
        if (a->radio_started)
            radio_stop(a->radio);
        radio_close(a->radio);
    }
    child_free(&a->rtl433);
    child_free(&a->readsb);
    if (a->cfg.readsb.enabled && a->s1090.rg)
        sink_stop(&a->s1090);
    if (a->s433.rg)
        sink_stop(&a->s433);
    if (a->r433.buf)
        app_save_state(a, true);
    mqtt_stop(a->mqtt);
    http_close(&a->http);
    router_destroy(&a->rt);
    ring_free(&a->r1090);
    ring_free(&a->r433);
    if (a->sig_fd >= 0)
        close(a->sig_fd);
    if (a->timer_fd >= 0)
        close(a->timer_fd);
}
