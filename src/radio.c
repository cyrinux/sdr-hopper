/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <stdio.h>
#include <string.h>

#include "radio.h"

const char *band_name(band b)
{
    return b == BAND_433 ? "433" : "1090";
}

radio *radio_open(const char *spec, const radio_cfg *cfg, char *err, size_t errlen)
{
    if (!spec || strcmp(spec, "rtlsdr") == 0) {
#ifdef HAVE_RTLSDR
        return radio_rtlsdr_open(cfg, err, errlen);
#else
        snprintf(err, errlen, "built without librtlsdr");
        return NULL;
#endif
    }
    if (strncmp(spec, "sim:", 4) == 0 || strcmp(spec, "sim") == 0)
        return radio_sim_open(spec[3] == ':' ? spec + 4 : "", cfg, err, errlen);
    if (strncmp(spec, "file:", 5) == 0)
        return radio_file_open(spec + 5, cfg, err, errlen);
    snprintf(err, errlen, "unknown radio '%s' (rtlsdr, sim:<opts>, file:<prefix>)", spec);
    return NULL;
}
