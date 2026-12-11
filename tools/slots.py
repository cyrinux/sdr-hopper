#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Count decoded transmission slots in rtl_433 JSON output.

usage: slots.py <model> <id> <period_s> <duration_s> [--offset S] < rtl_433.json

Reads rtl_433 -F json lines (file mode, "time" like "@12.345s", or wall-clock
"YYYY-MM-DD HH:MM:SS" / unix). Lines for the same device within 2 s are one
slot. Prints decoded slots, expected slots (duration / period) and the ratio.
"""
import json
import sys
from datetime import datetime


def to_seconds(t):
    if isinstance(t, (int, float)):
        return float(t)
    if t.startswith("@"):
        return float(t[1:].rstrip("s"))
    return datetime.strptime(t, "%Y-%m-%d %H:%M:%S").timestamp()


def main():
    model, dev_id, period, duration = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), float(sys.argv[4])
    times = []
    for line in sys.stdin:
        try:
            j = json.loads(line)
        except ValueError:
            continue
        if j.get("model") == model and int(j.get("id", -1)) == dev_id:
            t = to_seconds(j["time"])
            if not times or t - times[-1] > 2.0:
                times.append(t)
    expected = duration / period
    print(json.dumps({"decoded": len(times), "expected": round(expected, 1),
                      "ratio": round(len(times) / expected, 3) if expected else None,
                      "times": [round(t, 3) for t in times]}))


if __name__ == "__main__":
    main()
