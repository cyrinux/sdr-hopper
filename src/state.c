/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "state.h"

#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "cJSON.h"
#include "log.h"

#define STATE_VERSION 1
#define STATE_MAX_BYTES (64 * 1024)

saved_state state_capture(const sched *s, const config *c, double mono, double wall)
{
    saved_state st;
    memset(&st, 0, sizeof st);
    st.saved_unix = wall;
    for (int i = 0; i < s->n && i < c->n_track; i++) {
        const tracker *t = &s->trk[i];
        if (!trk_is_tracking(t) && !(t->p_old > 0))
            continue;
        saved_dev *d = &st.dev[st.n++];
        snprintf(d->model, sizeof d->model, "%s", c->track[i].model);
        d->id = c->track[i].id;
        d->has_channel = c->track[i].has_channel;
        d->channel = c->track[i].channel;
        d->tracking = trk_is_tracking(t);
        d->P = d->tracking ? t->P : t->p_old;
        d->phi_unix = d->tracking ? t->phi - mono + wall : 0;
        memcpy(d->C, t->C, sizeof d->C);
        d->sm = t->sm;
        d->hit_rate = t->hit_rate;
    }
    return st;
}

static int find_track(const config *c, const saved_dev *d)
{
    for (int i = 0; i < c->n_track; i++) {
        const track_cfg *t = &c->track[i];
        if (strcmp(t->model, d->model) == 0 && t->id == d->id && t->has_channel == d->has_channel &&
            (!t->has_channel || t->channel == d->channel))
            return i;
    }
    return -1;
}

sched state_apply(sched s, const saved_state *st, const config *c, double mono, double wall)
{
    double age = wall - st->saved_unix;
    for (int k = 0; k < st->n; k++) {
        const saved_dev *d = &st->dev[k];
        int i = find_track(c, d);
        if (i < 0 || i >= s.n)
            continue;
        if (!d->tracking) {
            s.trk[i] = trk_init();
            s.trk[i].p_old = d->P;
            continue;
        }
        s.trk[i] = trk_restore(d->P, d->phi_unix - wall + mono, d->C, d->sm, d->hit_rate, age,
                               &s.tp[i], mono);
        LOGI("restored %s/%lld: %s, period %.4f s, saved %.0f s ago", d->model, d->id,
             trk_state_name(s.trk[i].st), d->P, age);
    }
    return sched_tick(s, mono);
}

static cJSON *dev_json(const saved_dev *d)
{
    cJSON *o = cJSON_CreateObject();
    cJSON_AddStringToObject(o, "model", d->model);
    cJSON_AddNumberToObject(o, "id", (double)d->id);
    if (d->has_channel)
        cJSON_AddNumberToObject(o, "channel", d->channel);
    cJSON_AddBoolToObject(o, "tracking", d->tracking);
    cJSON_AddNumberToObject(o, "period", d->P);
    cJSON_AddNumberToObject(o, "phi_unix", d->phi_unix);
    double c3[3] = {d->C[0][0], d->C[0][1], d->C[1][1]};
    cJSON_AddItemToObject(o, "C", cJSON_CreateDoubleArray(c3, 3));
    cJSON_AddNumberToObject(o, "sm", d->sm);
    cJSON_AddNumberToObject(o, "hit_rate", d->hit_rate);
    return o;
}

char *state_encode(const saved_state *st)
{
    cJSON *root = cJSON_CreateObject();
    cJSON_AddNumberToObject(root, "version", STATE_VERSION);
    cJSON_AddNumberToObject(root, "saved_unix", st->saved_unix);
    cJSON *arr = cJSON_AddArrayToObject(root, "devices");
    for (int i = 0; i < st->n; i++)
        cJSON_AddItemToArray(arr, dev_json(&st->dev[i]));
    char *txt = cJSON_PrintUnformatted(root);
    cJSON_Delete(root);
    return txt;
}

static bool num(const cJSON *o, const char *k, double *out)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(o, k);
    if (!cJSON_IsNumber(v) || !isfinite(v->valuedouble))
        return false;
    *out = v->valuedouble;
    return true;
}

/* Bounds on a decoded device; anything else is dropped (the device then
 * starts in SEARCH). */
static bool dev_sane(const saved_dev *d, double id, double ch)
{
    const double c00 = d->C[0][0], c01 = d->C[0][1], c11 = d->C[1][1];
    bool cov_ok = isfinite(c00) && isfinite(c01) && isfinite(c11) && c00 >= 0 && c11 >= 0 &&
                  c00 < 1e4 && c11 < 1.0 && c01 * c01 <= c00 * c11 * (1 + 1e-9) + 1e-300;
    return cov_ok && id >= -1 && id <= 1e15 && (!d->has_channel || (ch >= 0 && ch <= 255)) &&
           d->P >= 0 && d->P <= 86400 && (!d->tracking || d->P > 0) && d->sm >= 0 && d->sm < 60 &&
           d->hit_rate >= 0 && d->hit_rate <= 1;
}

static bool dev_from_json(const cJSON *o, saved_dev *d)
{
    memset(d, 0, sizeof *d);
    const cJSON *model = cJSON_GetObjectItemCaseSensitive(o, "model");
    const cJSON *C = cJSON_GetObjectItemCaseSensitive(o, "C");
    double id = 0, ch = 0;
    if (!cJSON_IsString(model) || strlen(model->valuestring) >= sizeof d->model ||
        !num(o, "id", &id) || !num(o, "period", &d->P) || !num(o, "phi_unix", &d->phi_unix) ||
        !num(o, "sm", &d->sm) || !num(o, "hit_rate", &d->hit_rate) || cJSON_GetArraySize(C) != 3)
        return false;
    strcpy(d->model, model->valuestring);
    d->id = (id >= -1 && id <= 1e15) ? (long long)id : -1;
    d->has_channel = num(o, "channel", &ch);
    d->channel = (ch >= 0 && ch <= 255) ? (int)ch : -1;
    d->tracking = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(o, "tracking"));
    double c[3];
    for (int i = 0; i < 3; i++) {
        const cJSON *e = cJSON_GetArrayItem(C, i);
        if (!cJSON_IsNumber(e))
            return false;
        c[i] = e->valuedouble;
    }
    d->C[0][0] = c[0];
    d->C[0][1] = d->C[1][0] = c[1];
    d->C[1][1] = c[2];
    return dev_sane(d, id, ch);
}

int state_decode(const char *json, saved_state *out)
{
    memset(out, 0, sizeof *out);
    cJSON *root = cJSON_Parse(json);
    double ver = 0;
    const cJSON *arr = cJSON_GetObjectItemCaseSensitive(root, "devices");
    int rc = -1;
    if (num(root, "version", &ver) && ver == STATE_VERSION &&
        num(root, "saved_unix", &out->saved_unix) && cJSON_IsArray(arr)) {
        rc = 0;
        for (const cJSON *e = arr->child; e && out->n < MAX_TRACK; e = e->next) {
            saved_dev *d = &out->dev[out->n];
            /* The saved phase must be the next arrival after the save time. */
            if (dev_from_json(e, d) &&
                (!d->tracking || fabs(d->phi_unix - out->saved_unix) <= d->P + 60.0))
                out->n++;
        }
    }
    cJSON_Delete(root);
    return rc;
}

int state_save(const char *path, const saved_state *st, bool durable)
{
    char tmp[CFG_PATH + 8];
    snprintf(tmp, sizeof tmp, "%s.tmp", path);
    char *txt = state_encode(st);
    FILE *f = txt ? fopen(tmp, "w") : NULL;
    int rc = -1;
    if (f) {
        bool ok = fputs(txt, f) >= 0;
        ok &= fflush(f) == 0 && (!durable || fsync(fileno(f)) == 0);
        ok &= fclose(f) == 0;
        rc = ok && rename(tmp, path) == 0 ? 0 : -1;
    }
    if (rc != 0)
        LOGW("cannot save state to %s: %s", path, strerror(errno));
    free(txt);
    return rc;
}

int state_load(const char *path, saved_state *out)
{
    FILE *f = fopen(path, "r");
    if (!f)
        return -1;
    char *buf = malloc(STATE_MAX_BYTES);
    size_t n = buf ? fread(buf, 1, STATE_MAX_BYTES - 1, f) : 0;
    fclose(f);
    int rc = -1;
    if (buf && n > 0) {
        buf[n] = '\0';
        rc = state_decode(buf, out);
    }
    free(buf);
    if (rc != 0)
        LOGW("ignoring unreadable state file %s", path);
    return rc;
}
