/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Minimal test harness: each test binary defines tests with TEST(name) and
 * lists them in main() via RUN(name). */
#ifndef SDR_HOPPER_T_H
#define SDR_HOPPER_T_H

#include <math.h>
#include <stdio.h>
#include <stdlib.h>

static int t_failures;
static int t_checks;

#define TEST(name) static void name(void)
#define RUN(name)                                                                                  \
    do {                                                                                           \
        int before_ = t_failures;                                                                  \
        name();                                                                                    \
        printf("%s %s\n", t_failures == before_ ? "ok  " : "FAIL", #name);                         \
    } while (0)
#define T_DONE()                                                                                   \
    do {                                                                                           \
        printf("%d checks, %d failures\n", t_checks, t_failures);                                  \
        return t_failures ? 1 : 0;                                                                 \
    } while (0)

#define CHECK(cond)                                                                                \
    do {                                                                                           \
        t_checks++;                                                                                \
        if (!(cond)) {                                                                             \
            t_failures++;                                                                          \
            fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #cond);               \
        }                                                                                          \
    } while (0)

#define CHECK_NEAR(a, b, tol)                                                                      \
    do {                                                                                           \
        double a_ = (double)(a), b_ = (double)(b);                                                 \
        t_checks++;                                                                                \
        if (!(fabs(a_ - b_) <= (tol))) {                                                           \
            t_failures++;                                                                          \
            fprintf(stderr, "%s:%d: %s = %.9g, expected %.9g +/- %g\n", __FILE__, __LINE__, #a,    \
                    a_, b_, (double)(tol));                                                        \
        }                                                                                          \
    } while (0)

#define CHECK_EQ(a, b)                                                                             \
    do {                                                                                           \
        long long a_ = (long long)(a), b_ = (long long)(b);                                        \
        t_checks++;                                                                                \
        if (a_ != b_) {                                                                            \
            t_failures++;                                                                          \
            fprintf(stderr, "%s:%d: %s = %lld, expected %lld\n", __FILE__, __LINE__, #a, a_, b_);  \
        }                                                                                          \
    } while (0)

#endif
