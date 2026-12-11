#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Line-coverage gate on the core modules (learner, scheduler, router, DSP).
# Usage: tools/coverage.sh [min-percent]   (needs cargo-llvm-cov)
set -eu
MIN=${1:-80}
CORE="acquire.rs learner.rs scheduler.rs state.rs router.rs router/ctl.rs fir.rs filler.rs clockslave.rs events.rs config.rs config_check.rs"
cargo llvm-cov --no-default-features --release --json --summary-only --output-path target/cov.json
python3 - "$MIN" $CORE <<'PY'
import json, sys
mn = float(sys.argv[1]); core = sys.argv[2:]
files = json.load(open("target/cov.json"))["data"][0]["files"]
pct = {f["filename"].split("/src/", 1)[-1]: f["summary"]["lines"]["percent"] for f in files}
bad = 0
for c in core:
    p = pct.get(c)
    ok = p is not None and p >= mn
    bad += not ok
    print(f"{'ok  ' if ok else 'FAIL'}  {c:20s} {p if p is not None else 0:6.2f}%")
sys.exit(1 if bad else 0)
PY
