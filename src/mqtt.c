/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "mqtt.h"

#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"
#include "status_json.h"

#ifdef HAVE_MOSQUITTO
#include <mosquitto.h>

#define MQTT_KEEPALIVE 30

struct mqtt_client {
    struct mosquitto *mosq;
    config cfg;
    char t_status[CFG_STR + 16], t_avail[CFG_STR + 16], t_cmd[CFG_STR + 16];
    _Atomic int override;
};

static void publish_discovery(mqtt_client *m)
{
    int n = discovery_count(m->cfg.n_track);
    for (int k = 0; k < n; k++) {
        char topic[CFG_STR * 3];
        char *doc = discovery_doc(&m->cfg.mqtt, &m->cfg, k, topic, sizeof topic);
        if (doc)
            mosquitto_publish(m->mosq, NULL, topic, (int)strlen(doc), doc, 1, true);
        free(doc);
    }
}

static void on_connect(struct mosquitto *mosq, void *ud, int rc)
{
    mqtt_client *m = ud;
    if (rc != 0) {
        LOGW("mqtt: connection refused (%s)", mosquitto_connack_string(rc));
        return;
    }
    LOGI("mqtt: connected");
    mosquitto_publish(mosq, NULL, m->t_avail, 6, "online", 1, true);
    mosquitto_subscribe(mosq, NULL, m->t_cmd, 1);
    if (m->cfg.mqtt.discovery)
        publish_discovery(m);
}

static void on_message(struct mosquitto *mosq, void *ud, const struct mosquitto_message *msg)
{
    (void)mosq;
    mqtt_client *m = ud;
    char v[32] = "";
    if (msg->payloadlen > 0 && msg->payloadlen < (int)sizeof v)
        memcpy(v, msg->payload, (size_t)msg->payloadlen);
    int mode = run_mode_parse(v);
    if (mode < 0)
        LOGW("mqtt: ignoring an unknown mode override (%d bytes)", msg->payloadlen);
    else
        atomic_store(&m->override, mode);
}

static int connect_client(mqtt_client *m)
{
    const mqtt_cfg *q = &m->cfg.mqtt;
    if (q->username[0] &&
        mosquitto_username_pw_set(m->mosq, q->username, q->password[0] ? q->password : NULL))
        return -1;
    if (mosquitto_will_set(m->mosq, m->t_avail, 7, "offline", 1, true) != MOSQ_ERR_SUCCESS)
        return -1;
    mosquitto_connect_callback_set(m->mosq, on_connect);
    mosquitto_message_callback_set(m->mosq, on_message);
    mosquitto_reconnect_delay_set(m->mosq, 2, 60, true);
    int rc = mosquitto_connect_async(m->mosq, q->host, q->port, MQTT_KEEPALIVE);
    if (rc != MOSQ_ERR_SUCCESS)
        LOGW("mqtt: connect to %s:%d failed now (%s), will retry", q->host, q->port,
             mosquitto_strerror(rc));
    return mosquitto_loop_start(m->mosq) == MOSQ_ERR_SUCCESS ? 0 : -1;
}

mqtt_client *mqtt_start(const config *c)
{
    if (!c->mqtt.host[0])
        return NULL;
    mosquitto_lib_init();
    mqtt_client *m = calloc(1, sizeof *m);
    if (!m)
        return NULL;
    m->cfg = *c;
    atomic_init(&m->override, -1);
    snprintf(m->t_status, sizeof m->t_status, "%s/status", c->mqtt.status_topic);
    snprintf(m->t_avail, sizeof m->t_avail, "%s/availability", c->mqtt.status_topic);
    snprintf(m->t_cmd, sizeof m->t_cmd, "%s/cmd/mode", c->mqtt.status_topic);
    m->mosq = mosquitto_new(NULL, true, m);
    if (!m->mosq || connect_client(m) != 0) {
        LOGE("mqtt: cannot start client");
        if (m->mosq)
            mosquitto_destroy(m->mosq);
        free(m);
        return NULL;
    }
    return m;
}

void mqtt_stop(mqtt_client *m)
{
    if (!m)
        return;
    mosquitto_publish(m->mosq, NULL, m->t_avail, 7, "offline", 1, true);
    mosquitto_disconnect(m->mosq);
    mosquitto_loop_stop(m->mosq, false);
    mosquitto_destroy(m->mosq);
    mosquitto_lib_cleanup();
    free(m);
}

void mqtt_publish_status(mqtt_client *m, const char *json)
{
    if (m && json)
        mosquitto_publish(m->mosq, NULL, m->t_status, (int)strlen(json), json, 0, true);
}

int mqtt_take_override(mqtt_client *m)
{
    return m ? atomic_exchange(&m->override, -1) : -1;
}

#else

mqtt_client *mqtt_start(const config *c)
{
    if (c->mqtt.host[0])
        LOGW("built without libmosquitto: MQTT status disabled");
    return NULL;
}
void mqtt_stop(mqtt_client *m)
{
    (void)m;
}
void mqtt_publish_status(mqtt_client *m, const char *json)
{
    (void)m;
    (void)json;
}
int mqtt_take_override(mqtt_client *m)
{
    (void)m;
    return -1;
}

#endif
