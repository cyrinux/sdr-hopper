#!/bin/sh
# Line coverage gate for the core modules.
# Usage: tools/coverage.sh <build-dir> [min-percent] [file...]
# The build must be configured with -DSDRH_COVERAGE=ON and ctest must have run.
set -eu
build=${1:?build dir}
min=${2:-80}
shift 2 2>/dev/null || shift $#
files=${*:-"learner.c acquire.c scheduler.c fir.c filler.c router.c clockslave.c ring.c events.c config.c config_fields.c state.c"}
objdir="$build/CMakeFiles/sdrh_core.dir/src"
fail=0
for f in $files; do
    gcda="$objdir/$f.gcda"
    if [ ! -f "$gcda" ]; then
        echo "MISSING $f (no coverage data)"
        fail=1
        continue
    fi
    pct=$(cd "$objdir" && gcov -n -o . "$f.gcda" 2>/dev/null |
        awk -v want="$f" '
            /^File / { cur = $2; gsub(/\047/, "", cur); n = split(cur, p, "/"); cur = p[n] }
            /^Lines executed:/ && cur == want { sub(/Lines executed:/, ""); sub(/%.*/, ""); print; exit }')
    if [ -z "$pct" ]; then
        echo "MISSING $f (gcov gave no line count)"
        fail=1
    elif awk -v p="$pct" -v m="$min" 'BEGIN { exit !(p + 0 < m + 0) }'; then
        echo "LOW     $f $pct%"
        fail=1
    else
        echo "ok      $f $pct%"
    fi
done
exit $fail
