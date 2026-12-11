/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Table-driven JSON -> config field mapping (internal to config.c). */
#ifndef SDR_HOPPER_CONFIG_FIELDS_H
#define SDR_HOPPER_CONFIG_FIELDS_H

#include <stddef.h>

#include "cJSON.h"
#include "config.h"

int config_apply_root(const cJSON *root, config *c, char *err, size_t errlen);
void config_default_track(track_cfg *t);

#endif
