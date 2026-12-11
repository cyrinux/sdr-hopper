/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdio.h>

#include "radio.h"

radio *radio_sim_open(const char *opts, const radio_cfg *cfg, char *err, size_t errlen)
{
    (void)opts;
    (void)cfg;
    snprintf(err, errlen, "simulator not built yet");
    return NULL;
}
