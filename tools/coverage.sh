#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Line-coverage gate on the core modules (learner, scheduler, router, DSP),
# plus reports: target/cov.json, target/lcov.info and target/cov-html/.
# In GitHub Actions the table is also written to the job summary.
# Usage: tools/coverage.sh [min-percent]   (needs cargo-llvm-cov)
set -eu
MIN=${1:-80}
CORE="acquire.rs learner.rs scheduler.rs state.rs router.rs router/ctl.rs fir.rs filler.rs clockslave.rs events.rs config.rs config_check.rs"

# Run the tests once, then build every report from the same profile data.
# Instrumented binaries write their profile at exit (seconds on a slow
# runner): widen the wall-clock bounds of the daemon shutdown tests.
export SDRH_TEST_TIME_SLACK=3
cargo llvm-cov clean --workspace
cargo llvm-cov --no-default-features --release --no-report
cargo llvm-cov report --release --json --summary-only --output-path target/cov.json
cargo llvm-cov report --release --lcov --output-path target/lcov.info
cargo llvm-cov report --release --html --output-dir target/cov-html

# shellcheck disable=SC2086 # CORE is a word list on purpose.
python3 - "$MIN" $CORE <<'PY'
import json, os, sys

mn = float(sys.argv[1])
core = sys.argv[2:]
data = json.load(open("target/cov.json"))["data"][0]
pct = {f["filename"].split("/src/", 1)[-1]: f["summary"]["lines"]["percent"] for f in data["files"]}
total = data["totals"]["lines"]["percent"]

rows = []
bad = 0
for name in core:
    p = pct.get(name)
    ok = p is not None and p >= mn
    bad += not ok
    rows.append((name, p if p is not None else 0.0, ok))
    print(f"{'ok  ' if ok else 'FAIL'}  {name:20s} {rows[-1][1]:6.2f}%")
print(f"      {'total (all files)':20s} {total:6.2f}%")

summary = os.environ.get("GITHUB_STEP_SUMMARY")
if summary:
    with open(summary, "a") as out:
        verdict = "passed" if not bad else f"FAILED ({bad} below {mn:g} %)"
        out.write(f"## Line coverage: gate {verdict}\n\n")
        out.write(f"Core modules must stay at or above {mn:g} %. Whole crate: **{total:.1f} %**.\n\n")
        out.write("| Core module | Lines covered | Gate |\n|---|---:|:---:|\n")
        for name, p, ok in rows:
            out.write(f"| `{name}` | {p:.1f} % | {'✅' if ok else '❌'} |\n")
        out.write("\nFull HTML report and `lcov.info`: see the run's artifacts.\n")

sys.exit(1 if bad else 0)
PY
