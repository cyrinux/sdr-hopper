/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Status over MQTT (libmosquitto, own network thread): retained status every
 * STATUS_EVERY_S, availability with last will, Home Assistant discovery, and
 * the mode override command topic. */
#ifndef SDR_HOPPER_MQTT_H
#define SDR_HOPPER_MQTT_H

#include <stdbool.h>

#include "config.h"

typedef struct mqtt_client mqtt_client;

/* NULL when MQTT is disabled (empty host) or unavailable. */
mqtt_client *mqtt_start(const config *c);
void mqtt_stop(mqtt_client *m);
void mqtt_publish_status(mqtt_client *m, const char *json);
/* Returns a pending override from the command topic, or -1. */
int mqtt_take_override(mqtt_client *m);

#endif
