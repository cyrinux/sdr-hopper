/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "app.h"
#include "bench.h"
#include "config.h"
#include "log.h"

typedef struct {
    const char *config;
    const char *radio;
    const char *record;
    const char *out;
    int bench;
} cli;

static void usage(void)
{
    fputs("usage: sdr-hopper --config <file> [--radio rtlsdr|sim:<opts>|file:<prefix>]\n"
          "                  [--bench-retune N] [--record <spec> --out <prefix>] [--version]\n",
          stderr);
}

static int parse_cli(int argc, char **argv, cli *o)
{
    *o = (cli){.radio = "rtlsdr"};
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        const char *v = i + 1 < argc ? argv[i + 1] : NULL;
        if (strcmp(a, "--version") == 0)
            return puts("sdr-hopper " SDRH_VERSION), 1;
        if (!v)
            return usage(), -1;
        if (strcmp(a, "--config") == 0)
            o->config = v;
        else if (strcmp(a, "--radio") == 0)
            o->radio = v;
        else if (strcmp(a, "--record") == 0)
            o->record = v;
        else if (strcmp(a, "--out") == 0)
            o->out = v;
        else if (strcmp(a, "--bench-retune") == 0)
            o->bench = atoi(v);
        else
            return usage(), -1;
        i++;
    }
    return 0;
}

int main(int argc, char **argv)
{
    cli o;
    int rc = parse_cli(argc, argv, &o);
    if (rc != 0)
        return rc > 0 ? 0 : 2;
    config c;
    char err[256];
    if (o.config ? config_load(o.config, &c, err, sizeof err)
                 : config_parse("{}", &c, err, sizeof err))
        return LOGE("config: %s", err), 2;
    log_set_level((log_level)c.log_level);
    if (o.bench)
        return bench_retune(&c, o.radio, o.bench);
    if (o.record)
        return record_capture(&c, o.radio, o.record, o.out);
    if (!o.config)
        return usage(), 2;
    static app a;
    int code = app_init(&a, &c, o.radio) == 0 ? app_run(&a) : 1;
    app_teardown(&a);
    LOGI("exit %d", code);
    return code;
}
