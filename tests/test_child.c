/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include "child.h"
#include "t.h"
#include "timeutil.h"

/* Reads the child's whole stdout (blocking). */
static void slurp(child *c, char *out, size_t cap)
{
    int fl = fcntl(c->stdout_fd, F_GETFL);
    fcntl(c->stdout_fd, F_SETFL, fl & ~O_NONBLOCK);
    size_t n = 0;
    ssize_t r;
    while (n + 1 < cap && (r = read(c->stdout_fd, out + n, cap - 1 - n)) > 0)
        n += (size_t)r;
    out[n] = '\0';
}

/* The daemon runs with TERM/INT/HUP/CHLD blocked and SIGPIPE ignored, and
 * with Supervisor credentials in its environment: none of it may leak. */
TEST(default_signals_and_scrubbed_env)
{
    sigset_t blk;
    sigemptyset(&blk);
    sigaddset(&blk, SIGTERM);
    sigaddset(&blk, SIGCHLD);
    sigprocmask(SIG_BLOCK, &blk, NULL);
    signal(SIGPIPE, SIG_IGN);
    setenv("SUPERVISOR_TOKEN", "secret-token", 1);
    setenv("MQTT_PASSWORD", "inherited", 1);
    child c;
    child_init(&c, "probe", false, true);
    child_arg(&c, "/bin/sh");
    child_arg(&c, "-c");
    child_arg(&c, "grep -E '^Sig(Blk|Ign)' /proc/self/status; env");
    child_env(&c, "MQTT_PASSWORD", "configured");
    CHECK_EQ(child_spawn(&c, mono_now()), 0);
    char out[65536];
    slurp(&c, out, sizeof out);
    int st;
    waitpid(c.pid, &st, 0);
    c.pid = 0;
    /* Only the signals the daemon itself blocks or ignores are checked: a
     * build sandbox may start us with others ignored already. */
    const unsigned long long ours =
        (1ULL << (SIGTERM - 1)) | (1ULL << (SIGCHLD - 1)) | (1ULL << (SIGPIPE - 1));
    const char *blk = strstr(out, "SigBlk:\t"), *ign = strstr(out, "SigIgn:\t");
    CHECK(blk && ign);
    if (blk && ign) {
        CHECK((strtoull(blk + 8, NULL, 16) & ours) == 0);
        CHECK((strtoull(ign + 8, NULL, 16) & ours) == 0);
    }
    CHECK(strstr(out, "secret-token") == NULL);
    CHECK(strstr(out, "MQTT_PASSWORD=configured") != NULL);
    CHECK(strstr(out, "inherited") == NULL);
    child_stop(&c);
    child_free(&c);
    unsetenv("SUPERVISOR_TOKEN");
    unsetenv("MQTT_PASSWORD");
    sigprocmask(SIG_UNBLOCK, &blk, NULL);
}

TEST(stop_all_kills_stubborn_children_within_grace)
{
    child a, b;
    child *both[] = {&a, &b};
    for (int i = 0; i < 2; i++) {
        child_init(both[i], i ? "b" : "a", true, false);
        child_arg(both[i], "/bin/sh");
        child_arg(both[i], "-c");
        child_arg(both[i], "trap '' TERM; while :; do sleep 0.05; done");
        CHECK_EQ(child_spawn(both[i], mono_now()), 0);
    }
    sleep_s(0.3); /* let the traps install */
    double t0 = mono_now();
    child_stop_all(both, 2, 1.0);
    double took = mono_now() - t0;
    CHECK(took >= 0.9 && took < 1.6); /* one grace for both, not one each */
    CHECK(a.pid == 0 && b.pid == 0);
    child_free(&a);
    child_free(&b);
}

TEST(stop_all_is_quick_for_cooperative_children)
{
    child a;
    child *one[] = {&a};
    child_init(&a, "cat", true, false);
    child_arg(&a, "cat");
    CHECK_EQ(child_spawn(&a, mono_now()), 0);
    double t0 = mono_now();
    child_stop_all(one, 1, 2.0);
    CHECK(mono_now() - t0 < 0.5);
    child_free(&a);
}

int main(void)
{
    RUN(default_signals_and_scrubbed_env);
    RUN(stop_all_kills_stubborn_children_within_grace);
    RUN(stop_all_is_quick_for_cooperative_children);
    T_DONE();
}
