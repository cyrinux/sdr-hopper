/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "config_fields.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"

typedef enum {
    F_INT,     /* int, range checked */
    F_LL,      /* long long */
    F_U32,     /* uint32_t */
    F_DBL,     /* double */
    F_NDBL,    /* double or null (NaN) */
    F_NINT,    /* int or null; presence flag at off2 */
    F_BOOL,    /* bool */
    F_STR,     /* char[len] */
    F_GAIN,    /* "auto" | "max" | dB number -> tenths */
    F_ARGS,    /* array of strings -> char[CFG_MAX_EXTRA][CFG_STR], count at off2 */
    F_INTLIST, /* array of ints -> int[CFG_MAX_PROTOCOLS], count at off2 */
    F_FILLER,  /* "noise" | "silence" */
    F_MODE,    /* run_mode */
    F_LOGLVL,  /* log level */
} ftype;

typedef struct {
    const char *key;
    ftype type;
    size_t off;
    double min;
    double max;
    size_t len;  /* F_STR buffer size */
    size_t off2; /* F_NINT flag, F_ARGS/F_INTLIST count */
} field;

#define FLD(st, k, t, lo, hi) {#k, t, offsetof(st, k), lo, hi, 0, 0}
#define FSTR(st, k, minlen) {#k, F_STR, offsetof(st, k), minlen, 0, sizeof(((st *)0)->k), 0}
#define FCNT(st, k, t, cnt) {#k, t, offsetof(st, k), 0, 0, 0, offsetof(st, cnt)}

static const field k_radio[] = {
    FLD(radio_cfg, device, F_INT, 0, 31),           FLD(radio_cfg, ppm, F_INT, -500, 500),
    FLD(radio_cfg, gain_1090, F_GAIN, 0, 60),       FLD(radio_cfg, gain_433, F_GAIN, 0, 60),
    FLD(radio_cfg, freq_1090, F_U32, 24e6, 1766e6), FLD(radio_cfg, freq_433, F_U32, 24e6, 1766e6),
    FLD(radio_cfg, bias_tee, F_BOOL, 0, 0),         FLD(radio_cfg, settle_buffers, F_INT, 1, 64),
    FLD(radio_cfg, clock_slip_ms, F_INT, 20, 5000), {0},
};

static const field k_readsb[] = {
    FLD(readsb_cfg, enabled, F_BOOL, 0, 0),
    FSTR(readsb_cfg, path, 1),
    FSTR(readsb_cfg, json_dir, 1),
    FLD(readsb_cfg, beast_port, F_INT, 1, 65535),
    FLD(readsb_cfg, lat, F_NDBL, -90, 90),
    FLD(readsb_cfg, lon, F_NDBL, -180, 180),
    FCNT(readsb_cfg, extra_args, F_ARGS, n_extra),
    {0},
};

static const field k_rtl433[] = {
    FSTR(rtl433_cfg, path, 1),
    FCNT(rtl433_cfg, protocols, F_INTLIST, n_protocols),
    FSTR(rtl433_cfg, convert, 1),
    FLD(rtl433_cfg, digital_gain, F_DBL, 0.1, 32),
    FLD(rtl433_cfg, filler, F_FILLER, 0, 0),
    FSTR(rtl433_cfg, mqtt_base, 0),
    FCNT(rtl433_cfg, extra_args, F_ARGS, n_extra),
    {0},
};

static const field k_mqtt[] = {
    FSTR(mqtt_cfg, host, 0),
    FLD(mqtt_cfg, port, F_INT, 1, 65535),
    FSTR(mqtt_cfg, username, 0),
    FSTR(mqtt_cfg, password, 0),
    FSTR(mqtt_cfg, status_topic, 1),
    FLD(mqtt_cfg, discovery, F_BOOL, 0, 0),
    FSTR(mqtt_cfg, discovery_prefix, 1),
    {0},
};

static const field k_track[] = {
    FSTR(track_cfg, model, 1),
    FLD(track_cfg, id, F_LL, -1, 1e15),
    {"channel", F_NINT, offsetof(track_cfg, channel), 0, 255, 0, offsetof(track_cfg, has_channel)},
    FLD(track_cfg, burst_ms, F_INT, 10, 5000),
    FLD(track_cfg, required, F_BOOL, 0, 0),
    {0},
};

static const field k_learner[] = {
    FLD(learner_cfg, period_min_s, F_DBL, 1, 3600),
    FLD(learner_cfg, period_max_s, F_DBL, 1, 3600),
    FLD(learner_cfg, acq_hits, F_INT, 3, ACQ_KEEP),
    FLD(learner_cfg, acq_sigma_s, F_DBL, 0.005, 2),
    FLD(learner_cfg, margin_min_s, F_DBL, 0.01, 30),
    FLD(learner_cfg, margin_max_s, F_DBL, 0.01, 60),
    FLD(learner_cfg, latency_ms, F_INT, 0, 5000),
    FLD(learner_cfg, max_433_duty, F_DBL, 0.001, 1),
    FLD(learner_cfg, min_1090_duty, F_DBL, 0, 0.999),
    FLD(learner_cfg, search_max_s, F_DBL, 10, 86400),
    FLD(learner_cfg, search_retry_s, F_DBL, 0, 86400),
    FLD(learner_cfg, verify_every_s, F_DBL, 0, 7 * 86400),
    FLD(learner_cfg, state_max_age_s, F_DBL, 0, 30 * 86400),
    {0},
};

static int fail(char *err, size_t errlen, const char *sec, const char *key, const char *why)
{
    snprintf(err, errlen, "%s%s%s: %s", sec, *sec ? "." : "", key, why);
    return -1;
}

static int num_in_range(const cJSON *v, const field *f, double *out)
{
    if (!cJSON_IsNumber(v))
        return -1;
    double d = v->valuedouble;
    if (!isfinite(d) || d < f->min || d > f->max)
        return -2;
    *out = d;
    return 0;
}

static int set_number(const cJSON *v, const field *f, char *base, const char *sec, char *err,
                      size_t errlen)
{
    double d = 0;
    int rc = num_in_range(v, f, &d);
    if (rc == -1)
        return fail(err, errlen, sec, f->key, "must be a number");
    if (rc == -2) {
        char why[96];
        snprintf(why, sizeof why, "out of range [%g, %g]", f->min, f->max);
        return fail(err, errlen, sec, f->key, why);
    }
    bool integral = f->type != F_DBL && f->type != F_NDBL;
    if (integral && d != floor(d))
        return fail(err, errlen, sec, f->key, "must be an integer");
    switch (f->type) {
    case F_INT: *(int *)(base + f->off) = (int)d; break;
    case F_LL: *(long long *)(base + f->off) = (long long)d; break;
    case F_U32: *(uint32_t *)(base + f->off) = (uint32_t)d; break;
    case F_NINT:
        *(int *)(base + f->off) = (int)d;
        *(bool *)(base + f->off2) = true;
        break;
    default: *(double *)(base + f->off) = d; break;
    }
    return 0;
}

static int set_gain(const cJSON *v, const field *f, char *base, const char *sec, char *err,
                    size_t errlen)
{
    int *dst = (int *)(base + f->off);
    if (cJSON_IsString(v) && strcmp(v->valuestring, "auto") == 0)
        return *dst = GAIN_AUTO, 0;
    if (cJSON_IsString(v) && strcmp(v->valuestring, "max") == 0)
        return *dst = GAIN_MAX, 0;
    double d = 0;
    cJSON tmp = {0};
    if (cJSON_IsString(v)) {
        /* Home Assistant add-on options carry gains as strings. */
        char *end = NULL;
        tmp.type = cJSON_Number;
        tmp.valuedouble = strtod(v->valuestring, &end);
        if (end == v->valuestring || *end != '\0')
            tmp.type = cJSON_String;
        v = &tmp;
    }
    if (num_in_range(v, f, &d) != 0)
        return fail(err, errlen, sec, f->key, "must be \"auto\", \"max\" or dB in [0, 60]");
    *dst = (int)lround(d * 10.0);
    return 0;
}

static int set_string(const cJSON *v, const field *f, char *base, const char *sec, char *err,
                      size_t errlen)
{
    if (!cJSON_IsString(v))
        return fail(err, errlen, sec, f->key, "must be a string");
    size_t n = strlen(v->valuestring);
    if (n >= f->len)
        return fail(err, errlen, sec, f->key, "too long");
    if (n < (size_t)f->min)
        return fail(err, errlen, sec, f->key, "must not be empty");
    memcpy(base + f->off, v->valuestring, n + 1);
    return 0;
}

static int set_list(const cJSON *v, const field *f, char *base, const char *sec, char *err,
                    size_t errlen)
{
    if (!cJSON_IsArray(v))
        return fail(err, errlen, sec, f->key, "must be an array");
    int max = f->type == F_ARGS ? CFG_MAX_EXTRA : CFG_MAX_PROTOCOLS;
    int n = cJSON_GetArraySize(v);
    if (n > max)
        return fail(err, errlen, sec, f->key, "too many entries");
    int i = 0;
    for (const cJSON *e = v->child; e; e = e->next, i++) {
        if (f->type == F_ARGS) {
            if (!cJSON_IsString(e) || strlen(e->valuestring) >= CFG_STR)
                return fail(err, errlen, sec, f->key, "entries must be strings under 128 bytes");
            char (*dst)[CFG_STR] = (char (*)[CFG_STR])(base + f->off);
            memcpy(dst[i], e->valuestring, strlen(e->valuestring) + 1);
        } else {
            if (!cJSON_IsNumber(e) || e->valuedouble < 1 || e->valuedouble > 9999 ||
                e->valuedouble != floor(e->valuedouble))
                return fail(err, errlen, sec, f->key, "entries must be protocol numbers");
            ((int *)(base + f->off))[i] = (int)e->valuedouble;
        }
    }
    *(int *)(base + f->off2) = n;
    return 0;
}

static int set_enum(const cJSON *v, const field *f, char *base, const char *sec, char *err,
                    size_t errlen)
{
    const char *s = cJSON_IsString(v) ? v->valuestring : NULL;
    int val = -1;
    if (f->type == F_MODE)
        val = run_mode_parse(s);
    else if (f->type == F_LOGLVL)
        val = log_level_parse(s);
    else if (s && strcmp(s, "noise") == 0)
        val = FILLER_NOISE;
    else if (s && strcmp(s, "silence") == 0)
        val = FILLER_SILENCE;
    if (val < 0)
        return fail(err, errlen, sec, f->key, "unknown value");
    *(int *)(base + f->off) = val;
    return 0;
}

static int set_field(const cJSON *v, const field *f, char *base, const char *sec, char *err,
                     size_t errlen)
{
    if (cJSON_IsNull(v) && (f->type == F_NDBL || f->type == F_NINT)) {
        if (f->type == F_NDBL)
            *(double *)(base + f->off) = NAN;
        else
            *(bool *)(base + f->off2) = false;
        return 0;
    }
    switch (f->type) {
    case F_BOOL:
        if (!cJSON_IsBool(v))
            return fail(err, errlen, sec, f->key, "must be true or false");
        *(bool *)(base + f->off) = cJSON_IsTrue(v);
        return 0;
    case F_STR: return set_string(v, f, base, sec, err, errlen);
    case F_GAIN: return set_gain(v, f, base, sec, err, errlen);
    case F_ARGS:
    case F_INTLIST: return set_list(v, f, base, sec, err, errlen);
    case F_FILLER:
    case F_MODE:
    case F_LOGLVL: return set_enum(v, f, base, sec, err, errlen);
    default: return set_number(v, f, base, sec, err, errlen);
    }
}

static int apply_one(const cJSON *e, const field *tab, void *dst, const char *sec, char *err,
                     size_t errlen)
{
    const field *f = tab;
    while (f->key && strcmp(f->key, e->string) != 0)
        f++;
    if (!f->key)
        return fail(err, errlen, sec, e->string, "unknown key");
    return set_field(e, f, dst, sec, err, errlen);
}

static int apply_object(const cJSON *obj, const field *tab, void *dst, const char *sec, char *err,
                        size_t errlen)
{
    if (!cJSON_IsObject(obj))
        return fail(err, errlen, "", sec, "must be an object");
    for (const cJSON *e = obj->child; e; e = e->next)
        if (apply_one(e, tab, dst, sec, err, errlen) != 0)
            return -1;
    return 0;
}

static int apply_tracks(const cJSON *arr, config *c, char *err, size_t errlen)
{
    if (!cJSON_IsArray(arr))
        return fail(err, errlen, "", "track", "must be an array");
    int n = cJSON_GetArraySize(arr);
    if (n > MAX_TRACK)
        return fail(err, errlen, "", "track", "at most 8 entries");
    int i = 0;
    for (const cJSON *e = arr->child; e; e = e->next, i++) {
        char sec[24];
        snprintf(sec, sizeof sec, "track[%d]", i);
        config_default_track(&c->track[i]);
        if (apply_object(e, k_track, &c->track[i], sec, err, errlen) != 0)
            return -1;
    }
    c->n_track = n;
    return 0;
}

static const field k_top[] = {
    {"mode", F_MODE, offsetof(config, mode), 0, 0, 0, 0},
    {"log_level", F_LOGLVL, offsetof(config, log_level), 0, 0, 0, 0},
    {"state_file", F_STR, offsetof(config, state_file), 0, 0, CFG_PATH, 0},
    {0},
};

static int apply_http(const cJSON *v, config *c, char *err, size_t errlen)
{
    static const field k_http[] = {
        {"port", F_INT, offsetof(config, http_port), 0, 65535, 0, 0},
        {"bind", F_STR, offsetof(config, http_bind), 1, 0, sizeof(((config *)0)->http_bind), 0},
        {"cors_origin", F_STR, offsetof(config, http_cors), 0, 0, CFG_STR, 0},
        {0},
    };
    return apply_object(v, k_http, c, "http", err, errlen);
}

int config_apply_root(const cJSON *root, config *c, char *err, size_t errlen)
{
    for (const cJSON *e = root->child; e; e = e->next) {
        const char *k = e->string;
        int rc;
        if (strcmp(k, "radio") == 0)
            rc = apply_object(e, k_radio, &c->radio, k, err, errlen);
        else if (strcmp(k, "readsb") == 0)
            rc = apply_object(e, k_readsb, &c->readsb, k, err, errlen);
        else if (strcmp(k, "rtl433") == 0)
            rc = apply_object(e, k_rtl433, &c->rtl433, k, err, errlen);
        else if (strcmp(k, "mqtt") == 0)
            rc = apply_object(e, k_mqtt, &c->mqtt, k, err, errlen);
        else if (strcmp(k, "learner") == 0)
            rc = apply_object(e, k_learner, &c->learner, k, err, errlen);
        else if (strcmp(k, "track") == 0)
            rc = apply_tracks(e, c, err, errlen);
        else if (strcmp(k, "http") == 0)
            rc = apply_http(e, c, err, errlen);
        else
            rc = apply_one(e, k_top, c, "", err, errlen);
        if (rc != 0)
            return -1;
    }
    return 0;
}
