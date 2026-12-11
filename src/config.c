/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "config.h"

#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <stdbool.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "config_fields.h"
#include "log.h"

static const char *const k_modes[] = {"auto", "adsb_only", "rtl433_only"};

const char *run_mode_name(run_mode m)
{
    return (m >= MODE_AUTO && m <= MODE_RTL433_ONLY) ? k_modes[m] : "?";
}

int run_mode_parse(const char *s)
{
    for (int i = 0; i <= MODE_RTL433_ONLY; i++)
        if (s && strcmp(s, k_modes[i]) == 0)
            return i;
    return -1;
}

static void defaults_radio(radio_cfg *r)
{
    *r = (radio_cfg){.device = DEF_DEVICE,
                     .ppm = DEF_PPM,
                     .gain_1090 = DEF_GAIN_1090,
                     .gain_433 = DEF_GAIN_433,
                     .freq_1090 = DEF_FREQ_1090,
                     .freq_433 = DEF_FREQ_433,
                     .bias_tee = DEF_BIAS_TEE,
                     .settle_buffers = DEF_SETTLE_BUFFERS,
                     .clock_slip_ms = DEF_CLOCK_SLIP_MS};
}

static void defaults_learner(learner_cfg *l)
{
    *l = (learner_cfg){.period_min_s = DEF_PERIOD_MIN_S,
                       .period_max_s = DEF_PERIOD_MAX_S,
                       .acq_hits = DEF_ACQ_HITS,
                       .acq_sigma_s = DEF_ACQ_SIGMA_S,
                       .margin_min_s = DEF_MARGIN_MIN_S,
                       .margin_max_s = DEF_MARGIN_MAX_S,
                       .latency_ms = DEF_LATENCY_MS,
                       .max_433_duty = DEF_MAX_433_DUTY,
                       .min_1090_duty = DEF_MIN_1090_DUTY,
                       .search_max_s = DEF_SEARCH_MAX_S,
                       .search_retry_s = DEF_SEARCH_RETRY_S,
                       .verify_every_s = DEF_VERIFY_EVERY_S,
                       .state_max_age_s = DEF_STATE_MAX_AGE_S};
}

void config_default_track(track_cfg *t)
{
    memset(t, 0, sizeof *t);
    t->id = -1;
    t->burst_ms = DEF_BURST_MS;
    t->required = true;
}

void config_defaults(config *c)
{
    memset(c, 0, sizeof *c);
    defaults_radio(&c->radio);
    c->readsb.enabled = true;
    snprintf(c->readsb.path, sizeof c->readsb.path, "%s", DEF_READSB_PATH);
    snprintf(c->readsb.json_dir, sizeof c->readsb.json_dir, "%s", DEF_READSB_JSON_DIR);
    c->readsb.beast_port = DEF_BEAST_PORT;
    c->readsb.lat = NAN;
    c->readsb.lon = NAN;
    snprintf(c->rtl433.path, sizeof c->rtl433.path, "%s", DEF_RTL433_PATH);
    snprintf(c->rtl433.convert, sizeof c->rtl433.convert, "%s", DEF_RTL433_CONVERT);
    c->rtl433.digital_gain = DEF_DIGITAL_GAIN;
    c->rtl433.filler = FILLER_NOISE;
    c->mqtt.port = DEF_MQTT_PORT;
    snprintf(c->mqtt.status_topic, sizeof c->mqtt.status_topic, "%s", DEF_STATUS_TOPIC);
    c->mqtt.discovery = true;
    snprintf(c->mqtt.discovery_prefix, sizeof c->mqtt.discovery_prefix, "%s", DEF_DISCOVERY_PREFIX);
    c->n_track = 0;
    defaults_learner(&c->learner);
    c->http_port = DEF_HTTP_PORT;
    snprintf(c->http_bind, sizeof c->http_bind, "%s", DEF_HTTP_BIND);
    snprintf(c->state_file, sizeof c->state_file, "%s", DEF_STATE_FILE);
    c->mode = MODE_AUTO;
    c->log_level = LOG_INFO;
}

/* Characters that would split rtl_433's "-F mqtt://host:port,retain=0,..."
 * option or the shell-free argv it lands in. */
static bool bad_option_chars(const char *s)
{
    for (const unsigned char *p = (const unsigned char *)s; *p; p++)
        if (*p <= ' ' || *p == ',' || *p == '=' || *p == '"' || *p == '\\' || *p == '\'' ||
            *p == 0x7f)
            return true;
    return false;
}

/* MQTT topic prefix: no wildcards, no empty levels, no control characters. */
static bool bad_topic(const char *t, bool allow_empty)
{
    if (!t[0])
        return !allow_empty;
    if (t[0] == '/' || t[strlen(t) - 1] == '/' || strstr(t, "//"))
        return true;
    for (const unsigned char *p = (const unsigned char *)t; *p; p++)
        if (*p < ' ' || *p == '+' || *p == '#' || *p == 0x7f)
            return true;
    return false;
}

static bool is_ip(const char *s)
{
    unsigned char buf[sizeof(struct in6_addr)];
    return inet_pton(AF_INET, s, buf) == 1 || inet_pton(AF_INET6, s, buf) == 1;
}

static bool has_ctrl(const char *s)
{
    for (const unsigned char *p = (const unsigned char *)s; *p; p++)
        if (*p < ' ' || *p == 0x7f)
            return true;
    return false;
}

static int safety_checks(const config *c, char *err, size_t errlen)
{
    const mqtt_cfg *m = &c->mqtt;
    if (bad_option_chars(m->host) || strchr(m->host, '/'))
        return snprintf(err, errlen, "mqtt.host contains a forbidden character"), -1;
    if (bad_option_chars(c->rtl433.mqtt_base) || bad_topic(c->rtl433.mqtt_base, true))
        return snprintf(err, errlen, "rtl433.mqtt_base must be a plain topic prefix"), -1;
    if (bad_topic(m->status_topic, false))
        return snprintf(err, errlen,
                        "mqtt.status_topic must be a topic prefix without + # or empty levels"),
               -1;
    if (bad_topic(m->discovery_prefix, false))
        return snprintf(err, errlen,
                        "mqtt.discovery_prefix must be a topic prefix without + # or empty levels"),
               -1;
    if (has_ctrl(m->username) || has_ctrl(m->password))
        return snprintf(err, errlen, "mqtt.username/password contain control characters"), -1;
    if (!is_ip(c->http_bind))
        return snprintf(err, errlen, "http.bind must be an IPv4 or IPv6 address"), -1;
    if (has_ctrl(c->http_cors))
        return snprintf(err, errlen, "http.cors_origin contains control characters"), -1;
    return 0;
}

static int cross_checks(const config *c, char *err, size_t errlen)
{
    if (safety_checks(c, err, errlen) != 0)
        return -1;
    const learner_cfg *l = &c->learner;
    if (l->period_min_s >= l->period_max_s)
        return snprintf(err, errlen, "learner.period_min_s must be < period_max_s"), -1;
    if (l->margin_min_s > l->margin_max_s)
        return snprintf(err, errlen, "learner.margin_min_s must be <= margin_max_s"), -1;
    if (isnan(c->readsb.lat) != isnan(c->readsb.lon))
        return snprintf(err, errlen, "readsb.lat and readsb.lon must both be set or null"), -1;
    if (c->mode == MODE_AUTO && c->n_track == 0)
        return snprintf(err, errlen, "mode auto needs at least one track[] entry"), -1;
    for (int i = 0; i < c->n_track; i++)
        if (c->track[i].model[0] == '\0')
            return snprintf(err, errlen, "track[%d].model is required", i), -1;
    return 0;
}

int config_parse(const char *json, config *out, char *err, size_t errlen)
{
    config c;
    config_defaults(&c);
    cJSON *root = cJSON_Parse(json);
    if (!root || !cJSON_IsObject(root)) {
        snprintf(err, errlen, "config is not a JSON object (near: %.40s)",
                 cJSON_GetErrorPtr() ? cJSON_GetErrorPtr() : "?");
        cJSON_Delete(root);
        return -1;
    }
    int rc = config_apply_root(root, &c, err, errlen);
    cJSON_Delete(root);
    if (rc == 0)
        rc = cross_checks(&c, err, errlen);
    if (rc == 0) {
        c.readsb.has_position = !isnan(c.readsb.lat);
        *out = c;
    }
    return rc;
}

int config_load(const char *path, config *out, char *err, size_t errlen)
{
    FILE *f = fopen(path, "rb");
    if (!f)
        return snprintf(err, errlen, "cannot open %s: %s", path, strerror(errno)), -1;
    char *buf = NULL;
    long len = -1;
    if (fseek(f, 0, SEEK_END) == 0 && (len = ftell(f)) >= 0 && len < (1 << 20) &&
        fseek(f, 0, SEEK_SET) == 0)
        buf = malloc((size_t)len + 1);
    int rc = -1;
    if (!buf)
        snprintf(err, errlen, "cannot read %s (size %ld)", path, len);
    else if (fread(buf, 1, (size_t)len, f) != (size_t)len)
        snprintf(err, errlen, "short read on %s", path);
    else {
        buf[len] = '\0';
        rc = config_parse(buf, out, err, errlen);
    }
    free(buf);
    fclose(f);
    return rc;
}
