/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "status_json.h"

#include <stdio.h>
#include <string.h>

#include "cJSON.h"

static cJSON *dev_json(const dev_status *d)
{
    cJSON *o = cJSON_CreateObject();
    cJSON_AddStringToObject(o, "model", d->model);
    cJSON_AddNumberToObject(o, "id", (double)d->id);
    cJSON_AddStringToObject(o, "state", d->state);
    cJSON_AddNumberToObject(o, "period_s", d->period_s);
    cJSON_AddNumberToObject(o, "phase_sigma_ms", d->phase_sigma_ms);
    cJSON_AddNumberToObject(o, "margin_ms", d->margin_ms);
    if (d->next_window_in_s >= 0)
        cJSON_AddNumberToObject(o, "next_window_in_s", d->next_window_in_s);
    else
        cJSON_AddNullToObject(o, "next_window_in_s");
    cJSON_AddNumberToObject(o, "hits", (double)d->hits);
    cJSON_AddNumberToObject(o, "misses", (double)d->misses);
    cJSON_AddNumberToObject(o, "consecutive_misses", d->consecutive_misses);
    cJSON_AddNumberToObject(o, "hit_rate", d->hit_rate);
    cJSON_AddNumberToObject(o, "decodes", (double)d->decodes);
    if (d->last_decode_age_s >= 0)
        cJSON_AddNumberToObject(o, "last_decode_age_s", d->last_decode_age_s);
    else
        cJSON_AddNullToObject(o, "last_decode_age_s");
    return o;
}

static cJSON *child_json(int pid, unsigned restarts)
{
    cJSON *o = cJSON_CreateObject();
    cJSON_AddNumberToObject(o, "pid", pid);
    cJSON_AddNumberToObject(o, "restarts", restarts);
    return o;
}

char *status_to_json(const status_snapshot *s)
{
    cJSON *r = cJSON_CreateObject();
    cJSON_AddStringToObject(r, "mode", s->mode);
    cJSON_AddStringToObject(r, "override", s->override);
    cJSON_AddNumberToObject(r, "uptime_s", (double)(long)s->uptime_s);
    cJSON *duty = cJSON_AddObjectToObject(r, "duty");
    cJSON_AddNumberToObject(duty, "adsb_5m", s->duty_adsb_5m);
    cJSON_AddNumberToObject(duty, "rtl433_5m", s->duty_rtl433_5m);
    cJSON *radio = cJSON_AddObjectToObject(r, "radio");
    cJSON_AddStringToObject(radio, "band", s->band);
    cJSON_AddNumberToObject(radio, "t_switch_ms", s->t_switch_ms);
    cJSON_AddNumberToObject(radio, "last_call_ms", s->last_call_ms);
    cJSON_AddNumberToObject(radio, "retunes", (double)s->retunes);
    cJSON_AddNumberToObject(radio, "retune_errors", (double)s->retune_errors);
    cJSON_AddNumberToObject(radio, "clock_slips", (double)s->clock_slips);
    cJSON_AddNumberToObject(radio, "dropped_1090", (double)s->dropped_1090);
    cJSON_AddNumberToObject(radio, "dropped_433", (double)s->dropped_433);
    cJSON_AddNumberToObject(radio, "buffers", (double)s->buffers);
    cJSON_AddNumberToObject(radio, "buffers_1090", (double)s->buffers_1090);
    cJSON_AddNumberToObject(radio, "buffers_433", (double)s->buffers_433);
    cJSON *devs = cJSON_AddArrayToObject(r, "devices");
    for (int i = 0; i < s->n; i++)
        cJSON_AddItemToArray(devs, dev_json(&s->dev[i]));
    cJSON *ch = cJSON_AddObjectToObject(r, "children");
    if (s->readsb_enabled)
        cJSON_AddItemToObject(ch, "readsb", child_json(s->readsb_pid, s->readsb_restarts));
    cJSON_AddItemToObject(ch, "rtl_433", child_json(s->rtl433_pid, s->rtl433_restarts));
    cJSON *ev = cJSON_AddObjectToObject(r, "rtl_433");
    cJSON_AddNumberToObject(ev, "lines", (double)s->lines);
    cJSON_AddNumberToObject(ev, "other_events", (double)s->other_events);
    char *txt = cJSON_PrintUnformatted(r);
    cJSON_Delete(r);
    return txt;
}

typedef struct {
    const char *key, *name, *tmpl, *unit, *icon;
} ent;

static const ent k_global[] = {
    {"mode", "Mode", "{{ value_json.mode }}", NULL, "mdi:radio-tower"},
    {"duty_433", "433 MHz duty", "{{ (value_json.duty.rtl433_5m * 100) | round(1) }}", "%",
     "mdi:percent"},
    {"duty_1090", "1090 MHz duty", "{{ (value_json.duty.adsb_5m * 100) | round(1) }}", "%",
     "mdi:airplane"},
    {"clock_slips", "Clock slips", "{{ value_json.radio.clock_slips }}", NULL, "mdi:clock-alert"},
    {"dropped", "Dropped buffers",
     "{{ value_json.radio.dropped_1090 + value_json.radio.dropped_433 }}", NULL, "mdi:alert"},
    {"retune_errors", "Retune errors", "{{ value_json.radio.retune_errors }}", NULL, "mdi:alert"},
};
#define N_GLOBAL ((int)(sizeof k_global / sizeof k_global[0]))

static const ent k_dev[] = {
    {"period", "period", "{{ value_json.devices[%d].period_s | round(4) }}", "s", "mdi:timer-sync"},
    {"phase_sigma", "phase sigma", "{{ value_json.devices[%d].phase_sigma_ms | round(1) }}", "ms",
     "mdi:sigma"},
    {"hit_rate", "hit rate", "{{ (value_json.devices[%d].hit_rate * 100) | round(1) }}", "%",
     "mdi:target"},
    {"consecutive_misses", "consecutive misses", "{{ value_json.devices[%d].consecutive_misses }}",
     NULL, "mdi:close-circle"},
    {"last_decode_age", "last decode age", "{{ value_json.devices[%d].last_decode_age_s }}", "s",
     "mdi:clock-outline"},
};
#define N_DEV ((int)(sizeof k_dev / sizeof k_dev[0]))

int discovery_count(int n_devices)
{
    return N_GLOBAL + N_DEV * n_devices + 1;
}

static cJSON *base_doc(const mqtt_cfg *m, const char *uid, const char *name)
{
    char buf[CFG_STR * 2];
    cJSON *o = cJSON_CreateObject();
    cJSON_AddStringToObject(o, "name", name);
    cJSON_AddStringToObject(o, "unique_id", uid);
    snprintf(buf, sizeof buf, "%s/status", m->status_topic);
    cJSON_AddStringToObject(o, "state_topic", buf);
    snprintf(buf, sizeof buf, "%s/availability", m->status_topic);
    cJSON_AddStringToObject(o, "availability_topic", buf);
    cJSON *dev = cJSON_AddObjectToObject(o, "device");
    cJSON *ids = cJSON_AddArrayToObject(dev, "identifiers");
    cJSON_AddItemToArray(ids, cJSON_CreateString(m->status_topic));
    cJSON_AddStringToObject(dev, "name", "SDR Hopper");
    cJSON_AddStringToObject(dev, "model", "sdr-hopper");
    cJSON_AddStringToObject(dev, "sw_version", SDRH_VERSION);
    return o;
}

static char *select_doc(const mqtt_cfg *m, char *topic, size_t tl)
{
    char uid[CFG_STR + 16], buf[CFG_STR * 2];
    snprintf(uid, sizeof uid, "%s_override", m->status_topic);
    snprintf(topic, tl, "%s/select/%s/config", m->discovery_prefix, uid);
    cJSON *o = base_doc(m, uid, "Mode override");
    snprintf(buf, sizeof buf, "%s/cmd/mode", m->status_topic);
    cJSON_AddStringToObject(o, "command_topic", buf);
    cJSON_AddStringToObject(o, "value_template", "{{ value_json.override }}");
    const char *opts[] = {"auto", "adsb_only", "rtl433_only"};
    cJSON_AddItemToObject(o, "options", cJSON_CreateStringArray(opts, 3));
    char *txt = cJSON_PrintUnformatted(o);
    cJSON_Delete(o);
    return txt;
}

char *discovery_doc(const mqtt_cfg *m, const config *c, int k, char *topic, size_t tl)
{
    if (k < 0 || k >= discovery_count(c->n_track))
        return NULL;
    if (k == discovery_count(c->n_track) - 1)
        return select_doc(m, topic, tl);
    char uid[CFG_STR * 2], name[CFG_STR * 2], tmpl[CFG_STR];
    const ent *e;
    if (k < N_GLOBAL) {
        e = &k_global[k];
        snprintf(uid, sizeof uid, "%s_%s", m->status_topic, e->key);
        snprintf(name, sizeof name, "%s", e->name);
        snprintf(tmpl, sizeof tmpl, "%s", e->tmpl);
    } else {
        int d = (k - N_GLOBAL) / N_DEV;
        e = &k_dev[(k - N_GLOBAL) % N_DEV];
        snprintf(uid, sizeof uid, "%s_%d_%s", m->status_topic, d, e->key);
        snprintf(name, sizeof name, "%s %lld %s", c->track[d].model, c->track[d].id, e->name);
        snprintf(tmpl, sizeof tmpl, e->tmpl, d);
    }
    snprintf(topic, tl, "%s/sensor/%s/config", m->discovery_prefix, uid);
    cJSON *o = base_doc(m, uid, name);
    cJSON_AddStringToObject(o, "value_template", tmpl);
    if (e->unit)
        cJSON_AddStringToObject(o, "unit_of_measurement", e->unit);
    cJSON_AddStringToObject(o, "icon", e->icon);
    char *txt = cJSON_PrintUnformatted(o);
    cJSON_Delete(o);
    return txt;
}
