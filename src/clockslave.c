/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "clockslave.h"

#include <math.h>

void clockslave_init(clockslave *c, double rate, double slip_s)
{
    *c = (clockslave){.rate = rate, .slip_s = slip_s, .t0 = NAN};
}

void clockslave_reset(clockslave *c, double t0)
{
    c->t0 = t0;
    c->written = 0;
    c->correcting = false;
}

double clockslave_error(const clockslave *c, double now)
{
    if (isnan(c->t0))
        return 0.0;
    return (double)c->written / c->rate - (now - c->t0);
}

cs_action clockslave_step(clockslave *c, double now, size_t n, bool may_adjust)
{
    cs_action a = {0, false};
    if (isnan(c->t0))
        clockslave_reset(c, now - (double)n / c->rate);
    /* Compare at the end of this buffer: written + n samples by time now. */
    double err = ((double)c->written + (double)n) / c->rate - (now - c->t0);
    double one_buf = (double)n / c->rate;
    if (!c->correcting && fabs(err) > c->slip_s) {
        c->correcting = true;
        c->slips++;
    }
    if (!c->correcting || !may_adjust)
        return a;
    if (err < 0) {
        a.pad_before = (size_t)llround(-err * c->rate);
        c->correcting = false;
    } else if (err > one_buf) {
        a.skip = true;
        c->correcting = err - one_buf > one_buf;
    } else {
        c->correcting = false;
    }
    return a;
}

void clockslave_commit(clockslave *c, size_t n)
{
    c->written += n;
}
