/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Child processes (readsb, rtl_433): spawn with pipes, forward stderr to the
 * log, restart with exponential backoff. */
#ifndef SDR_HOPPER_CHILD_H
#define SDR_HOPPER_CHILD_H

#include <stdbool.h>
#include <sys/types.h>

#include "events.h"

#define CHILD_MAX_ARGS 96
#define CHILD_MAX_ENV 8

typedef struct {
    char name[16];
    int argc;
    char *argv[CHILD_MAX_ARGS + 1]; /* owned strings, NULL-terminated */
    int envc;
    char *env[CHILD_MAX_ENV]; /* extra "K=V", owned */
    bool pipe_stdin;
    bool pipe_stdout;
    pid_t pid;     /* 0 when not running */
    int stdin_fd;  /* our write end, -1 if none */
    int stdout_fd; /* our read end, -1 if none */
    int stderr_fd; /* our read end, -1 if none */
    double started_at;
    double next_start; /* when to (re)start; 0 = now */
    int fails_in_row;
    unsigned restarts;
    line_buf errbuf;
} child;

void child_init(child *c, const char *name, bool pipe_stdin, bool pipe_stdout);
void child_free(child *c);
/* Appends an argument (copied). Returns -1 when full. */
int child_arg(child *c, const char *arg);
int child_argf(child *c, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
/* Adds an environment variable for the child (copied). */
int child_env(child *c, const char *key, const char *value);

/* Spawns now. Returns 0 or -1 (and schedules a retry). */
int child_spawn(child *c, double now);
bool child_due(const child *c, double now);

/* Record an exit seen by waitpid; closes pipes and schedules the restart.
 * Returns false when the child has failed CHILD_MAX_FAILS times in a row. */
bool child_exited(child *c, int status, double now);

/* Reads stderr and logs complete lines with the child's name. Returns -1 on EOF. */
int child_pump_stderr(child *c);

/* SIGTERM, wait up to 2 s, then SIGKILL; reaps. */
void child_stop(child *c);
/* Closes stdin and sends SIGTERM to all at once, waits up to grace_s in
 * total, then SIGKILLs the rest. */
void child_stop_all(child *const *cs, int n, double grace_s);

/* Backoff in seconds after n failures in a row (1, 2, 4 ... 30). */
double child_backoff(int fails_in_row);

#endif
