/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Test defaults: the generic defaults plus one tracked sensor. */
#ifndef SDR_HOPPER_TEST_CFG_H
#define SDR_HOPPER_TEST_CFG_H

#include <stdio.h>

#include "config.h"

static inline void test_defaults(config *c)
{
    config_defaults(c);
    c->n_track = 1;
    config_default_track(&c->track[0]);
    snprintf(c->track[0].model, sizeof c->track[0].model, "%s", "Emax-W6");
    c->track[0].id = 1428;
    c->rtl433.n_protocols = 1;
    c->rtl433.protocols[0] = 215;
}

#endif
