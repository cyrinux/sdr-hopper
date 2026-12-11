/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "test_cfg.h"
#include "cJSON.h"
#include "http.h"
#include "status_json.h"
#include "t.h"

TEST(status_json_shape)
{
    status_snapshot s;
    memset(&s, 0, sizeof s);
    s.mode = "locked";
    s.override = "auto";
    s.uptime_s = 12.7;
    s.duty_adsb_5m = 0.97;
    s.band = "1090";
    s.n = 1;
    snprintf(s.dev[0].model, sizeof s.dev[0].model, "Emax-W6");
    s.dev[0].id = 1428;
    s.dev[0].state = "locked";
    s.dev[0].period_s = 30.0004;
    s.dev[0].next_window_in_s = -1;
    s.dev[0].last_decode_age_s = 3.5;
    s.readsb_enabled = true;
    s.readsb_pid = 31;
    char *txt = status_to_json(&s);
    cJSON *j = cJSON_Parse(txt);
    CHECK(j != NULL);
    CHECK(strcmp(cJSON_GetObjectItem(j, "mode")->valuestring, "locked") == 0);
    CHECK_EQ(cJSON_GetObjectItem(j, "uptime_s")->valueint, 12);
    cJSON *d = cJSON_GetArrayItem(cJSON_GetObjectItem(j, "devices"), 0);
    CHECK(cJSON_IsNull(cJSON_GetObjectItem(d, "next_window_in_s")));
    CHECK_NEAR(cJSON_GetObjectItem(d, "last_decode_age_s")->valuedouble, 3.5, 1e-9);
    CHECK(cJSON_GetObjectItem(cJSON_GetObjectItem(j, "children"), "readsb") != NULL);
    cJSON_Delete(j);
    free(txt);
}

TEST(discovery_documents)
{
    config c;
    test_defaults(&c);
    int n = discovery_count(c.n_track);
    CHECK_EQ(n, 12);
    char topic[256];
    int selects = 0;
    for (int k = 0; k < n; k++) {
        char *doc = discovery_doc(&c.mqtt, &c, k, topic, sizeof topic);
        cJSON *j = cJSON_Parse(doc);
        CHECK(j != NULL);
        CHECK(strncmp(topic, "homeassistant/", 14) == 0);
        CHECK(strstr(topic, "/config") != NULL);
        CHECK(cJSON_GetObjectItem(j, "unique_id") != NULL);
        CHECK(strcmp(cJSON_GetObjectItem(j, "state_topic")->valuestring, "sdr_hopper/status") == 0);
        if (cJSON_GetObjectItem(j, "command_topic")) {
            selects++;
            CHECK(strcmp(cJSON_GetObjectItem(j, "command_topic")->valuestring,
                         "sdr_hopper/cmd/mode") == 0);
        }
        cJSON_Delete(j);
        free(doc);
    }
    CHECK_EQ(selects, 1);
    CHECK(discovery_doc(&c.mqtt, &c, n, topic, sizeof topic) == NULL);
    char *d = discovery_doc(&c.mqtt, &c, 6, topic, sizeof topic);
    CHECK(strstr(d, "devices[0].period_s") != NULL);
    CHECK(strstr(topic, "sdr_hopper_0_period") != NULL);
    free(d);
}

static char *st_cb(void *ctx)
{
    (void)ctx;
    return strdup("{\"mode\":\"x\"}");
}
static bool healthy_cb(void *ctx)
{
    return *(bool *)ctx;
}

TEST(http_routes)
{
    bool healthy = true;
    http_handlers h = {st_cb, healthy_cb, &healthy};
    char *body;
    const char *ct;
    CHECK_EQ(http_route("GET /status HTTP/1.1\r\n\r\n", "/tmp", &h, &body, &ct), 200);
    CHECK(strcmp(body, "{\"mode\":\"x\"}") == 0);
    free(body);
    CHECK_EQ(http_route("GET /healthz HTTP/1.0\r\n", "/tmp", &h, &body, &ct), 200);
    free(body);
    healthy = false;
    CHECK_EQ(http_route("GET /healthz HTTP/1.0\r\n", "/tmp", &h, &body, &ct), 503);
    free(body);
    CHECK_EQ(http_route("POST /status HTTP/1.0\r\n", "/tmp", &h, &body, &ct), 405);
    CHECK_EQ(http_route("GET /../../etc/passwd HTTP/1.0\r\n", "/tmp", &h, &body, &ct), 404);
    CHECK_EQ(http_route("garbage", "/tmp", &h, &body, &ct), 405);
    FILE *f = fopen("/tmp/aircraft.json", "w");
    fputs("{\"now\":1}", f);
    fclose(f);
    CHECK_EQ(http_route("GET /data/aircraft.json HTTP/1.0\r\n", "/tmp", &h, &body, &ct), 200);
    CHECK(strcmp(body, "{\"now\":1}") == 0);
    free(body);
    remove("/tmp/aircraft.json");
    CHECK_EQ(http_route("GET /data/aircraft.json HTTP/1.0\r\n", "/tmp", &h, &body, &ct), 404);
}

int main(void)
{
    RUN(status_json_shape);
    RUN(discovery_documents);
    RUN(http_routes);
    T_DONE();
}
