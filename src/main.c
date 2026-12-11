/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdio.h>
#include <string.h>

#include "config.h"
#include "log.h"

int main(int argc, char **argv)
{
    const char *path = NULL;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--version") == 0)
            return puts("sdr-hopper " SDRH_VERSION), 0;
        if (strcmp(argv[i], "--config") == 0 && i + 1 < argc)
            path = argv[++i];
    }
    config c;
    char err[256];
    if (!path)
        return LOGE("usage: sdr-hopper --config <file>"), 2;
    if (config_load(path, &c, err, sizeof err) != 0)
        return LOGE("config: %s", err), 2;
    LOGI("config ok");
    return 0;
}
