/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <string.h>

#include "test_cfg.h"
#include "events.h"
#include "t.h"

TEST(real_lines)
{
    rtl_event e;
    const char *emax =
        "{\"time\" : \"2024-01-01 12:00:00\", \"model\" : \"Emax-W6\", \"id\" : 1428, "
        "\"channel\" : 4, \"battery_ok\" : 1, \"temperature_C\" : 8.5, "
        "\"humidity\" : 77, \"wind_avg_km_h\" : 1.6, \"mic\" : \"CHECKSUM\"}";
    CHECK_EQ(event_parse(emax, &e), 0);
    CHECK(strcmp(e.model, "Emax-W6") == 0);
    CHECK(e.has_id && e.id == 1428);
    CHECK(e.has_channel && e.channel == 4);
    const char *str_id = "{\"model\":\"Foo\",\"id\":\"0042\",\"channel\":\"A\"}";
    CHECK_EQ(event_parse(str_id, &e), 0);
    CHECK(e.has_id && e.id == 42);
    CHECK(!e.has_channel);
}

TEST(malformed)
{
    rtl_event e;
    CHECK_EQ(event_parse("", &e), -1);
    CHECK_EQ(event_parse("{\"time\":\"x\"}", &e), -1);
    CHECK_EQ(event_parse("{\"model\":5}", &e), -1);
    CHECK_EQ(event_parse("[\"model\"]", &e), -1);
    CHECK_EQ(event_parse("{\"model\":\"Emax-W6\",", &e), -1);
    CHECK_EQ(event_parse("Found Rafael Micro R820T tuner", &e), -1);
    CHECK_EQ(event_parse("{\"model\":\"X\",\"id\":1.5}", &e), 0);
    CHECK(!e.has_id);
}

TEST(matching)
{
    config c;
    test_defaults(&c);
    c.n_track = 3;
    c.track[1] = c.track[0];
    strcpy(c.track[1].model, "Acurite-Tower");
    c.track[1].id = 7;
    c.track[1].has_channel = true;
    c.track[1].channel = 2;
    c.track[2] = c.track[0];
    strcpy(c.track[2].model, "AnyId");
    c.track[2].id = -1;
    rtl_event e = {.has_id = true, .id = 1428};
    strcpy(e.model, "Emax-W6");
    CHECK_EQ(event_match(&e, c.track, c.n_track), 0);
    e.id = 3813;
    CHECK_EQ(event_match(&e, c.track, c.n_track), -1);
    strcpy(e.model, "Acurite-Tower");
    e.id = 7;
    CHECK_EQ(event_match(&e, c.track, c.n_track), -1); /* channel missing */
    e.has_channel = true;
    e.channel = 2;
    CHECK_EQ(event_match(&e, c.track, c.n_track), 1);
    e.channel = 3;
    CHECK_EQ(event_match(&e, c.track, c.n_track), -1);
    strcpy(e.model, "AnyId");
    e.has_id = false;
    CHECK_EQ(event_match(&e, c.track, c.n_track), 2);
    e.has_id = false;
    strcpy(e.model, "Emax-W6");
    CHECK_EQ(event_match(&e, c.track, c.n_track), -1);
}

static int n_lines;
static char last[64];
static void on_line(const char *l, void *ctx)
{
    (void)ctx;
    n_lines++;
    snprintf(last, sizeof last, "%s", l);
}

TEST(line_splitting)
{
    line_buf lb = {0};
    line_feed(&lb, "ab", 2, on_line, NULL);
    CHECK_EQ(n_lines, 0);
    line_feed(&lb, "c\nde\n\nf", 7, on_line, NULL);
    CHECK_EQ(n_lines, 3);
    CHECK(strcmp(last, "") == 0);
    static char big[10000];
    memset(big, 'x', sizeof big);
    line_feed(&lb, big, sizeof big, on_line, NULL);
    line_feed(&lb, "\nok\n", 4, on_line, NULL);
    CHECK_EQ(n_lines, 4);
    CHECK(strcmp(last, "ok") == 0);
    CHECK_EQ(lb.overflows, 1);
}

int main(void)
{
    RUN(real_lines);
    RUN(malformed);
    RUN(matching);
    RUN(line_splitting);
    T_DONE();
}
