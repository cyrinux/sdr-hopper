/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "events.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"

/* rtl_433 prints ids and channels as numbers for most devices and as strings
 * for some; accept both when the string is an integer. */
static bool int_field(const cJSON *v, long long *out)
{
    if (cJSON_IsNumber(v) && v->valuedouble == floor(v->valuedouble)) {
        *out = (long long)v->valuedouble;
        return true;
    }
    if (cJSON_IsString(v) && v->valuestring[0]) {
        char *end = NULL;
        long long x = strtoll(v->valuestring, &end, 10);
        if (end && *end == '\0') {
            *out = x;
            return true;
        }
    }
    return false;
}

int event_parse(const char *line, rtl_event *out)
{
    memset(out, 0, sizeof *out);
    cJSON *j = cJSON_Parse(line);
    const cJSON *model = cJSON_GetObjectItemCaseSensitive(j, "model");
    int rc = -1;
    if (cJSON_IsObject(j) && cJSON_IsString(model) && strlen(model->valuestring) < CFG_STR) {
        strcpy(out->model, model->valuestring);
        out->has_id = int_field(cJSON_GetObjectItemCaseSensitive(j, "id"), &out->id);
        long long ch = 0;
        out->has_channel = int_field(cJSON_GetObjectItemCaseSensitive(j, "channel"), &ch);
        out->channel = (int)ch;
        rc = 0;
    }
    cJSON_Delete(j);
    return rc;
}

int event_match(const rtl_event *ev, const track_cfg *tracks, int n)
{
    for (int i = 0; i < n; i++) {
        const track_cfg *t = &tracks[i];
        if (strcmp(ev->model, t->model) != 0)
            continue;
        if (t->id >= 0 && (!ev->has_id || ev->id != t->id))
            continue;
        if (t->has_channel && (!ev->has_channel || ev->channel != t->channel))
            continue;
        return i;
    }
    return -1;
}

void line_feed(line_buf *lb, const char *data, size_t n, void (*fn)(const char *, void *),
               void *ctx)
{
    for (size_t i = 0; i < n; i++) {
        char c = data[i];
        if (c == '\n') {
            if (lb->len < sizeof lb->buf) {
                lb->buf[lb->len] = '\0';
                fn(lb->buf, ctx);
            }
            lb->len = 0;
            continue;
        }
        if (lb->len < sizeof lb->buf - 1)
            lb->buf[lb->len++] = c;
        else if (lb->len == sizeof lb->buf - 1) {
            lb->overflows++;
            lb->len = sizeof lb->buf; /* mark: drop until newline */
        }
    }
}
