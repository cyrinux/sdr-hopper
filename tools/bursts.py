#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Find on-air bursts in a CU8 recording and print their start time and length.

usage: bursts.py <file.cu8> <sample_rate> [--start-unix T] [--min-ms 5] [--snr-db 8]

The envelope is |x| smoothed over 0.2 ms; a burst is a run above
noise_floor * 10^(snr/20), with gaps under 5 ms bridged.
"""
import argparse
import json

import numpy as np


def envelope(path, rate, chunk_s=10.0):
    n = int(rate * chunk_s) * 2
    win = max(1, int(rate * 0.0002))
    with open(path, "rb") as f:
        while True:
            raw = np.frombuffer(f.read(n), np.uint8)
            if raw.size < 2:
                return
            x = raw[0::2].astype(np.float32) - 127.5 + 1j * (raw[1::2].astype(np.float32) - 127.5)
            yield np.convolve(np.abs(x), np.ones(win) / win, mode="same")


def runs(mask, gap):
    idx = np.flatnonzero(np.diff(np.concatenate([[0], mask.astype(np.int8), [0]])))
    starts, ends = idx[0::2], idx[1::2]
    out = []
    for s, e in zip(starts, ends):
        if out and s - out[-1][1] <= gap:
            out[-1] = (out[-1][0], e)
        else:
            out.append((s, e))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("path")
    ap.add_argument("rate", type=float)
    ap.add_argument("--start-unix", type=float, default=0.0)
    ap.add_argument("--min-ms", type=float, default=5.0)
    ap.add_argument("--snr-db", type=float, default=8.0)
    a = ap.parse_args()
    env = np.concatenate(list(envelope(a.path, a.rate)))
    floor = float(np.median(env))
    thr = floor * 10 ** (a.snr_db / 20)
    bursts = []
    for s, e in runs(env > thr, int(a.rate * 0.005)):
        ms = (e - s) / a.rate * 1e3
        if ms >= a.min_ms:
            peak_db = 20 * np.log10(env[s:e].max() / floor)
            bursts.append({"t": round(a.start_unix + s / a.rate, 3), "ms": round(ms, 1),
                           "snr_db": round(float(peak_db), 1)})
    for b in bursts:
        print(json.dumps(b))
    print(json.dumps({"floor": round(floor, 2), "n": len(bursts), "seconds": round(env.size / a.rate, 1)}))


if __name__ == "__main__":
    main()
