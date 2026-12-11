/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#include "config.h"
#include "t.h"

static int parse(const char *json, config *c, char *err)
{
    return config_parse(json, c, err, 256);
}

TEST(defaults_are_valid)
{
    config c;
    char err[256] = "";
    CHECK_EQ(parse("{}", &c, err), -1); /* auto mode needs a track entry */
    CHECK(strstr(err, "mode auto needs") != NULL);
    CHECK_EQ(parse("{\"mode\":\"adsb_only\"}", &c, err), 0);
    config_defaults(&c);
    CHECK_EQ(c.radio.freq_1090, 1090000000u);
    CHECK_EQ(c.radio.freq_433, 433920000u);
    CHECK_EQ(c.radio.gain_1090, GAIN_MAX);
    CHECK_EQ(c.radio.gain_433, GAIN_AUTO);
    CHECK_EQ(c.radio.settle_buffers, 2);
    CHECK_EQ(c.n_track, 0);
    CHECK_EQ(c.rtl433.n_protocols, 0);
    CHECK(strcmp(c.http_bind, "127.0.0.1") == 0);
    CHECK(c.http_cors[0] == '\0');
    CHECK_NEAR(c.rtl433.digital_gain, 3.0, 1e-12);
    CHECK_EQ(c.mode, MODE_AUTO);
    CHECK(!c.readsb.has_position);
    CHECK(c.mqtt.host[0] == '\0');
    CHECK_NEAR(c.learner.max_433_duty, 0.10, 1e-12);
    CHECK_EQ(c.http_port, 8080);
}

TEST(full_document)
{
    const char *j =
        "{\"radio\":{\"device\":1,\"ppm\":-3,\"gain_1090\":42.1,\"gain_433\":\"max\","
        "\"bias_tee\":true,\"settle_buffers\":6,\"clock_slip_ms\":300},"
        "\"readsb\":{\"enabled\":false,\"beast_port\":31005,\"lat\":48.5,\"lon\":2.25,"
        "\"extra\":[]},"
        "\"rtl433\":{\"protocols\":[215,40],\"digital_gain\":2.5,\"filler\":\"silence\","
        "\"mqtt_base\":\"rtl_433/x\",\"extra_args\":[\"-Y\",\"autolevel\"]},"
        "\"mqtt\":{\"host\":\"broker\",\"port\":1884,\"username\":\"u\",\"password\":\"p\"},"
        "\"track\":[{\"model\":\"A\",\"id\":7,\"channel\":2,\"burst_ms\":120,\"required\":false},"
        "{\"model\":\"B\",\"id\":8,\"channel\":null}],"
        "\"learner\":{\"acq_hits\":6,\"margin_min_s\":0.3},"
        "\"http\":{\"port\":0},\"mode\":\"adsb_only\",\"log_level\":\"debug\","
        "\"state_file\":\"/tmp/s.json\"}";
    config c;
    char err[256] = "";
    /* extra_args is the documented key; "extra" must be rejected. */
    CHECK_EQ(parse(j, &c, err), -1);
    CHECK(strstr(err, "readsb.extra: unknown key") != NULL);
}

TEST(full_document_valid)
{
    const char *j =
        "{\"radio\":{\"device\":1,\"ppm\":-3,\"gain_1090\":42.1,\"gain_433\":\"max\","
        "\"bias_tee\":true,\"settle_buffers\":6,\"clock_slip_ms\":300},"
        "\"readsb\":{\"enabled\":false,\"beast_port\":31005,\"lat\":48.5,\"lon\":2.25},"
        "\"rtl433\":{\"protocols\":[215,40],\"digital_gain\":2.5,\"filler\":\"silence\","
        "\"mqtt_base\":\"rtl_433/x\",\"extra_args\":[\"-Y\",\"autolevel\"]},"
        "\"mqtt\":{\"host\":\"broker\",\"port\":1884,\"username\":\"u\",\"password\":\"p\"},"
        "\"track\":[{\"model\":\"A\",\"id\":7,\"channel\":2,\"burst_ms\":120,\"required\":false},"
        "{\"model\":\"B\",\"id\":8,\"channel\":null}],"
        "\"learner\":{\"acq_hits\":6,\"margin_min_s\":0.3},"
        "\"http\":{\"port\":0},\"mode\":\"adsb_only\",\"log_level\":\"debug\","
        "\"state_file\":\"/tmp/s.json\"}";
    config c;
    char err[256] = "";
    CHECK_EQ(parse(j, &c, err), 0);
    CHECK_EQ(c.radio.device, 1);
    CHECK_EQ(c.radio.ppm, -3);
    CHECK_EQ(c.radio.gain_1090, 421);
    CHECK_EQ(c.radio.gain_433, GAIN_MAX);
    CHECK(c.radio.bias_tee);
    CHECK(!c.readsb.enabled);
    CHECK(c.readsb.has_position);
    CHECK_NEAR(c.readsb.lat, 48.5, 1e-12);
    CHECK_EQ(c.rtl433.n_protocols, 2);
    CHECK_EQ(c.rtl433.protocols[1], 40);
    CHECK_EQ(c.rtl433.filler, FILLER_SILENCE);
    CHECK_EQ(c.rtl433.n_extra, 2);
    CHECK(strcmp(c.rtl433.extra_args[1], "autolevel") == 0);
    CHECK(strcmp(c.mqtt.host, "broker") == 0);
    CHECK_EQ(c.n_track, 2);
    CHECK(c.track[0].has_channel);
    CHECK_EQ(c.track[0].channel, 2);
    CHECK(!c.track[0].required);
    CHECK(!c.track[1].has_channel);
    CHECK_EQ(c.track[1].burst_ms, 150);
    CHECK(c.track[1].required);
    CHECK_EQ(c.learner.acq_hits, 6);
    CHECK_NEAR(c.learner.margin_min_s, 0.3, 1e-12);
    CHECK_EQ(c.http_port, 0);
    CHECK_EQ(c.mode, MODE_ADSB_ONLY);
    CHECK_EQ(c.log_level, 0);
    CHECK(strcmp(c.state_file, "/tmp/s.json") == 0);
}

static void expect_error(const char *json, const char *needle)
{
    config c;
    char err[256] = "";
    int rc = parse(json, &c, err);
    CHECK_EQ(rc, -1);
    if (!strstr(err, needle)) {
        t_failures++;
        fprintf(stderr, "error '%s' lacks '%s' for %s\n", err, needle, json);
    }
}

TEST(errors)
{
    expect_error("[1]", "not a JSON object");
    expect_error("{", "not a JSON object");
    expect_error("{\"radio\":{\"ppm\":900}}", "radio.ppm: out of range");
    expect_error("{\"radio\":{\"ppm\":1.5}}", "radio.ppm: must be an integer");
    expect_error("{\"radio\":{\"ppm\":\"x\"}}", "radio.ppm: must be a number");
    expect_error("{\"radio\":{\"gain_433\":\"loud\"}}", "radio.gain_433");
    expect_error("{\"radio\":{\"gain_433\":99}}", "radio.gain_433");
    expect_error("{\"radio\":{\"bias_tee\":1}}", "true or false");
    expect_error("{\"radio\":3}", "radio: must be an object");
    expect_error("{\"radio\":{\"nope\":1}}", "radio.nope: unknown key");
    expect_error("{\"bogus\":1}", "bogus: unknown key");
    expect_error("{\"mode\":\"fast\"}", "mode: unknown value");
    expect_error("{\"log_level\":3}", "log_level: unknown value");
    expect_error("{\"rtl433\":{\"filler\":\"pink\"}}", "unknown value");
    expect_error("{\"rtl433\":{\"protocols\":[0]}}", "protocol numbers");
    expect_error("{\"rtl433\":{\"protocols\":5}}", "must be an array");
    expect_error("{\"rtl433\":{\"extra_args\":[1]}}", "entries must be strings");
    expect_error("{\"rtl433\":{\"path\":\"\"}}", "must not be empty");
    expect_error("{\"mqtt\":{\"host\":5}}", "must be a string");
    expect_error("{\"track\":{}}", "track: must be an array");
    expect_error("{\"track\":[{\"id\":1}]}", "track[0].model is required");
    expect_error("{\"track\":[]}", "mode auto needs");
    expect_error("{\"track\":[1,2,3,4,5,6,7,8,9]}", "at most 8");
    expect_error("{\"track\":[{\"model\":\"A\",\"channel\":300}]}", "track[0].channel");
    expect_error("{\"learner\":{\"period_min_s\":100,\"period_max_s\":50}}", "period_min_s");
    expect_error("{\"learner\":{\"margin_min_s\":5,\"margin_max_s\":1}}", "margin_min_s");
    expect_error("{\"readsb\":{\"lat\":48}}", "both be set");
    expect_error("{\"http\":{\"port\":70000}}", "http.port");
    expect_error("{\"http\":{\"bind\":\"localhost\"}}", "http.bind");
    expect_error("{\"mqtt\":{\"host\":\"b,retain=1\"}}", "mqtt.host");
    expect_error("{\"mqtt\":{\"host\":\"b x\"}}", "mqtt.host");
    expect_error("{\"rtl433\":{\"mqtt_base\":\"a,devices=x\"}}", "rtl433.mqtt_base");
    expect_error("{\"rtl433\":{\"mqtt_base\":\"a/#\"}}", "rtl433.mqtt_base");
    expect_error("{\"mqtt\":{\"status_topic\":\"a//b\"}}", "mqtt.status_topic");
    expect_error("{\"mqtt\":{\"discovery_prefix\":\"ha/+\"}}", "mqtt.discovery_prefix");
    expect_error("{\"mqtt\":{\"password\":\"a\\nb\"}}", "control characters");
    char longs[400] = "{\"mqtt\":{\"host\":\"";
    memset(longs + strlen(longs), 'a', 200);
    strcat(longs, "\"}}");
    expect_error(longs, "too long");
}

TEST(gain_as_string)
{
    config c;
    char err[256] = "";
    CHECK_EQ(
        parse("{\"mode\":\"adsb_only\",\"radio\":{\"gain_1090\":\"38.6\",\"gain_433\":\"auto\"}}",
              &c, err),
        0);
    CHECK_EQ(c.radio.gain_1090, 386);
    CHECK_EQ(parse("{\"radio\":{\"gain_1090\":\"38x\"}}", &c, err), -1);
}

TEST(track_empty_ok_when_not_auto)
{
    config c;
    char err[256] = "";
    CHECK_EQ(parse("{\"mode\":\"adsb_only\",\"track\":[]}", &c, err), 0);
    CHECK_EQ(c.n_track, 0);
}

TEST(load_file)
{
    char path[] = "/tmp/sdrh_cfg_XXXXXX";
    int fd = mkstemp(path);
    CHECK(fd >= 0);
    const char *j = "{\"mode\":\"rtl433_only\"}";
    CHECK_EQ(write(fd, j, strlen(j)), (long long)strlen(j));
    close(fd);
    config c;
    char err[256] = "";
    CHECK_EQ(config_load(path, &c, err, sizeof err), 0);
    CHECK_EQ(c.mode, MODE_RTL433_ONLY);
    unlink(path);
    CHECK_EQ(config_load("/nonexistent/x.json", &c, err, sizeof err), -1);
    CHECK(strstr(err, "cannot open") != NULL);
}

TEST(mode_names)
{
    CHECK(strcmp(run_mode_name(MODE_ADSB_ONLY), "adsb_only") == 0);
    CHECK(strcmp(run_mode_name((run_mode)9), "?") == 0);
    CHECK_EQ(run_mode_parse("auto"), MODE_AUTO);
    CHECK_EQ(run_mode_parse(NULL), -1);
}

int main(void)
{
    RUN(defaults_are_valid);
    RUN(full_document);
    RUN(full_document_valid);
    RUN(errors);
    RUN(gain_as_string);
    RUN(track_empty_ok_when_not_auto);
    RUN(load_file);
    RUN(mode_names);
    T_DONE();
}
