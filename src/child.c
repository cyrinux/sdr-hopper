/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "child.h"

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include "defaults.h"
#include "log.h"
#include "timeutil.h"

extern char **environ;

void child_init(child *c, const char *name, bool pipe_stdin, bool pipe_stdout)
{
    memset(c, 0, sizeof *c);
    snprintf(c->name, sizeof c->name, "%s", name);
    c->pipe_stdin = pipe_stdin;
    c->pipe_stdout = pipe_stdout;
    c->stdin_fd = c->stdout_fd = c->stderr_fd = -1;
}

void child_free(child *c)
{
    for (int i = 0; i < c->argc; i++)
        free(c->argv[i]);
    for (int i = 0; i < c->envc; i++)
        free(c->env[i]);
    c->argc = c->envc = 0;
}

int child_arg(child *c, const char *arg)
{
    if (c->argc >= CHILD_MAX_ARGS)
        return -1;
    c->argv[c->argc] = strdup(arg);
    if (!c->argv[c->argc])
        return -1;
    c->argv[++c->argc] = NULL;
    return 0;
}

int child_argf(child *c, const char *fmt, ...)
{
    char buf[512];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    return child_arg(c, buf);
}

int child_env(child *c, const char *key, const char *value)
{
    if (c->envc >= CHILD_MAX_ENV)
        return -1;
    size_t n = strlen(key) + strlen(value) + 2;
    c->env[c->envc] = malloc(n);
    if (!c->env[c->envc])
        return -1;
    snprintf(c->env[c->envc++], n, "%s=%s", key, value);
    return 0;
}

double child_backoff(int fails_in_row)
{
    double b = 1.0;
    for (int i = 1; i < fails_in_row && b < CHILD_BACKOFF_MAX_S; i++)
        b *= 2.0;
    return b > CHILD_BACKOFF_MAX_S ? CHILD_BACKOFF_MAX_S : b;
}

bool child_due(const child *c, double now)
{
    return c->pid == 0 && now >= c->next_start;
}

static void close_fd(int *fd)
{
    if (*fd >= 0)
        close(*fd);
    *fd = -1;
}

/* Variables never passed to decoders: Supervisor credentials, and MQTT
 * credentials that would shadow the ones set in c->env. */
static bool env_scrubbed(const char *kv)
{
    static const char *const drop[] = {
        "SUPERVISOR_TOKEN=", "HASSIO_TOKEN=", "MQTT_USERNAME=", "MQTT_PASSWORD="};
    for (size_t i = 0; i < sizeof drop / sizeof drop[0]; i++)
        if (strncmp(kv, drop[i], strlen(drop[i])) == 0)
            return true;
    return false;
}

static char **build_env(const child *c)
{
    size_t n = 0;
    while (environ && environ[n])
        n++;
    char **envp = calloc(n + (size_t)c->envc + 1, sizeof *envp);
    if (!envp)
        return NULL;
    size_t k = 0;
    for (size_t i = 0; i < n; i++)
        if (!env_scrubbed(environ[i]))
            envp[k++] = environ[i];
    for (int i = 0; i < c->envc; i++)
        envp[k++] = c->env[i];
    return envp;
}

/* pipes[0..2]: stdin, stdout, stderr as {read, write}; -1 when unused. */
static int make_pipes(const child *c, int p[3][2])
{
    for (int i = 0; i < 3; i++)
        p[i][0] = p[i][1] = -1;
    if (c->pipe_stdin && pipe2(p[0], O_CLOEXEC) != 0)
        return -1;
    if (c->pipe_stdout && pipe2(p[1], O_CLOEXEC) != 0)
        return -1;
    return pipe2(p[2], O_CLOEXEC);
}

static int spawn_with(child *c, int p[3][2], char **envp)
{
    posix_spawn_file_actions_t fa;
    if (posix_spawn_file_actions_init(&fa) != 0)
        return -1;
    if (p[0][0] >= 0)
        posix_spawn_file_actions_adddup2(&fa, p[0][0], 0);
    else
        posix_spawn_file_actions_addopen(&fa, 0, "/dev/null", O_RDONLY, 0);
    if (p[1][1] >= 0)
        posix_spawn_file_actions_adddup2(&fa, p[1][1], 1);
    else
        posix_spawn_file_actions_adddup2(&fa, p[2][1], 1);
    posix_spawn_file_actions_adddup2(&fa, p[2][1], 2);
    /* The daemon blocks TERM/INT/HUP/CHLD and ignores PIPE; children must
     * start with an empty mask and default dispositions. */
    posix_spawnattr_t at;
    if (posix_spawnattr_init(&at) != 0) {
        posix_spawn_file_actions_destroy(&fa);
        return -1;
    }
    sigset_t none, dfl;
    sigemptyset(&none);
    sigemptyset(&dfl);
    const int sigs[] = {SIGPIPE, SIGTERM, SIGINT, SIGHUP, SIGCHLD, SIGQUIT, SIGUSR1, SIGUSR2};
    for (size_t i = 0; i < sizeof sigs / sizeof sigs[0]; i++)
        sigaddset(&dfl, sigs[i]);
    posix_spawnattr_setsigmask(&at, &none);
    posix_spawnattr_setsigdefault(&at, &dfl);
    posix_spawnattr_setflags(&at, POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF);
    int rc = posix_spawnp(&c->pid, c->argv[0], &fa, &at, c->argv, envp);
    posix_spawnattr_destroy(&at);
    posix_spawn_file_actions_destroy(&fa);
    if (rc != 0) {
        c->pid = 0;
        errno = rc;
        return -1;
    }
    return 0;
}

int child_spawn(child *c, double now)
{
    int p[3][2];
    char **envp = build_env(c);
    int rc = (envp && make_pipes(c, p) == 0) ? spawn_with(c, p, envp) : -1;
    int err = errno;
    free(envp);
    close_fd(&p[0][0]);
    close_fd(&p[1][1]);
    close_fd(&p[2][1]);
    if (rc != 0) {
        close_fd(&p[0][1]);
        close_fd(&p[1][0]);
        close_fd(&p[2][0]);
        c->fails_in_row++;
        c->next_start = now + child_backoff(c->fails_in_row);
        LOGE("%s: cannot start %s: %s", c->name, c->argv[0], strerror(err));
        return -1;
    }
    c->stdin_fd = p[0][1];
    c->stdout_fd = p[1][0];
    c->stderr_fd = p[2][0];
    if (c->stdout_fd >= 0)
        fcntl(c->stdout_fd, F_SETFL, O_NONBLOCK);
    fcntl(c->stderr_fd, F_SETFL, O_NONBLOCK);
    c->started_at = now;
    c->errbuf.len = 0;
    LOGI("%s: started pid %d", c->name, (int)c->pid);
    return 0;
}

bool child_exited(child *c, int status, double now)
{
    if (WIFEXITED(status))
        LOGW("%s: pid %d exited with %d", c->name, (int)c->pid, WEXITSTATUS(status));
    else
        LOGW("%s: pid %d killed by signal %d", c->name, (int)c->pid, WTERMSIG(status));
    while (c->stderr_fd >= 0 && child_pump_stderr(c) == 0)
        ;
    c->pid = 0;
    close_fd(&c->stdin_fd);
    close_fd(&c->stdout_fd);
    close_fd(&c->stderr_fd);
    c->fails_in_row = (now - c->started_at >= CHILD_STABLE_S) ? 1 : c->fails_in_row + 1;
    c->restarts++;
    c->next_start = now + child_backoff(c->fails_in_row);
    return c->fails_in_row < CHILD_MAX_FAILS;
}

static void log_line(const char *line, void *ctx)
{
    const child *c = ctx;
    if (line[0])
        LOGI("[%s] %s", c->name, line);
}

int child_pump_stderr(child *c)
{
    char buf[4096];
    ssize_t n = read(c->stderr_fd, buf, sizeof buf);
    if (n > 0) {
        line_feed(&c->errbuf, buf, (size_t)n, log_line, c);
        return 0;
    }
    if (n < 0 && (errno == EAGAIN || errno == EINTR))
        return 1;
    close_fd(&c->stderr_fd);
    return -1;
}

void child_stop_all(child *const *cs, int n, double grace_s)
{
    int status = 0;
    for (int i = 0; i < n; i++) {
        close_fd(&cs[i]->stdin_fd);
        if (cs[i]->pid > 0)
            kill(cs[i]->pid, SIGTERM);
    }
    double deadline = mono_now() + grace_s;
    for (;;) {
        int alive = 0;
        for (int i = 0; i < n; i++) {
            if (cs[i]->pid > 0 && waitpid(cs[i]->pid, &status, WNOHANG) == cs[i]->pid)
                cs[i]->pid = 0;
            alive += cs[i]->pid > 0;
        }
        if (!alive || mono_now() >= deadline)
            break;
        sleep_s(0.02);
    }
    for (int i = 0; i < n; i++) {
        if (cs[i]->pid > 0) {
            LOGW("%s ignored SIGTERM, killing it", cs[i]->name);
            kill(cs[i]->pid, SIGKILL);
            waitpid(cs[i]->pid, &status, 0);
            cs[i]->pid = 0;
        }
        close_fd(&cs[i]->stdout_fd);
        close_fd(&cs[i]->stderr_fd);
    }
}

void child_stop(child *c)
{
    child *one[] = {c};
    child_stop_all(one, 1, CHILD_STOP_GRACE_S);
}
