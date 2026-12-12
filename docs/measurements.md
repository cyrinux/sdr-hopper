# Measurements

All numbers come from one RTL2832U + R820T dongle (rtl-sdr-blog library
v1.3.6) on a Raspberry Pi 5 (aarch64), indoor antenna, an Emax-W6 weather
station (rtl_433 protocol 215) transmitting every 30 s.

## M1: retune bench and reception baseline (2026-12-11)

Run with the image from `docker/Dockerfile`, both receivers stopped
(about 23 minutes without ADS-B):

```
sdr-hopper --bench-retune 200                      # SDRH_BENCH_TRACE=trace.csv
sdr-hopper --record 1090:10s,433:65s,1090:5s --out cap1
rtl_sdr -f 433920000 -s 250000 -g 0    -n 180000000 auto_433.92M_250k.cu8   # 12 min
rtl_sdr -f 433920000 -s 250000 -g 49.6 -n 120000000 max_433.92M_250k.cu8    #  8 min
```

### Retune call (`rtlsdr_set_tuner_gain_mode` / `_gain` + `rtlsdr_set_center_freq`)

| Direction | p50 | p90 | max | Buffers received during the call |
|---|---|---|---|---|
| to 433 (tuner AGC) | 60.4 ms | 60.5 ms | 60.9 ms | 8.9 |
| to 1090 (manual 49.6 dB) | 89.5 ms | 89.7 ms | 89.9 ms | 13.1 |
| all 200 | 60.9 ms | 89.6 ms | 89.9 ms (p99 89.8) | |

0 failed retunes out of 200. The plan assumed 25 ms; the real call is 2.4 to
3.6 times longer, mostly I2C traffic competing with the bulk stream. The
1090 direction is slower because it sets manual gain (two calls) as well.

### Settle

Median per-buffer power around each retune, indexed from the buffer counter
read when the call returns (`0` = first buffer counted after return):

```
to 433 : -3: 8.7 dB  -2: 30.0  -1: 28.8   0: 28.6   1: 28.6 ... 19: 28.6
to 1090: -3: 32.2    -2: 28.6  -1: 10.6   0: 10.7   1: 10.7 ... 19: 10.8
```

The new band's level is reached one to two buffers *before* the call
returns, with no transient afterwards (p10/p90 spreads are flat from buffer
0 on). So no extra analog settle is needed; `settle_buffers` default lowered
from 4 to 2 (one buffer of uncertainty about which buffer the counter
points at, plus one of margin) and the initial `t_switch` estimate raised
from 60 ms to 100 ms. The tuner thread keeps an EMA of call + settle.

The bench's automatic settle detector (1.5 dB band around the median of
buffers 12..30) reported p50 0, p99 13 buffers; the 13 are 7 retunes where a
433 burst or a Mode S-heavy buffer fell into the reference window, not slow
settling.

### Stream continuity

No short buffers, largest gap between callbacks 8.6 ms (one buffer is 6.8
ms), measured rate 2 399 961 samples/s over the bench, 0 dropped buffers in
the 80 s capture (384 729 088 bytes for 80.15 s).

### Burst length

From the 12-minute 250 kSps recording (`tools/bursts.py`, envelope 10 dB over
the noise floor): 24 bursts, **118.7 ms** each (118.4 to 118.8 ms), peak
envelope SNR 11.8 dB with tuner AGC. The rtl_433 decode timestamp equals the
burst start. `track[].burst_ms` default set to 150 (was 400).

The bursts repeat every 29.9990 s of dongle sample time, so transmitter and
dongle crystals differ by about 32 ppm; the learner tracks this in
`CLOCK_MONOTONIC` time.

### Reception baseline B (radio parked on 433)

Measured offline: both recordings decoded by stock rtl_433 25.12 in file
mode (`-r`), so every variant sees exactly the same RF.

| Recording | rtl_433 options | Decoded / slots | B |
|---|---|---|---|
| tuner AGC, 12 min | defaults | 24 / 24 | 1.00 |
| tuner AGC, 12 min | `-Y autolevel` | 24 / 24 | 1.00 |
| tuner AGC, 12 min | `-Y minlevel=-30` | 24 / 24 | 1.00 |
| manual 49.6 dB, 8 min | defaults | 16 / 16 | 1.00 |
| manual 49.6 dB, 8 min | `-Y autolevel` | 16 / 16 | 1.00 |
| manual 49.6 dB, 8 min | `-Y minlevel=-30` | 16 / 16 | 1.00 |

So during this hour reception was perfect while parked, with every variant.
The threshold effect predicted from synthetic data did not show up; the
default rtl_433 levels and tuner AGC are kept.

The 65 s 2.4 Msps segment of the capture on 433 was also decimated with the
same 145-tap Kaiser filter (numpy reimplementation) at digital gains 1, 2
and 3 and fed to rtl_433: 2 of 2 bursts decoded at every gain.

Captures stay outside git (`captures/`, ignored).

## M7: live acceptance and C/Rust A/B (2026-12-11)

Field condition: the window shutters near the antenna were closed during
the evening. The exact closing time is unknown, so runs after about 19:10
UTC may see more attenuation on both bands than the C acceptance did.
Absolute numbers from different sessions are therefore not compared; the
gate is the same-session comparison.

| Time (UTC) | Shutters |
| --- | --- |
| 2026-12-11, until about 19:10 | open |
| 2026-12-11 evening (exact time unknown) to 2026-12-12 07:36:25 | closed |
| from 2026-12-12 07:36:25 (unix 1797060985) | open |

The store add-on soak (`soak.jsonl`) carries the 07:36:25 change as an event
line; its samples before it are shutters closed, after it shutters open.

### C build, shutters open (17:51 to 19:10 UTC)

20 min `rtl433_only` baseline, then 60 min `auto` with the Emax-W6 tracked:

| | Value |
| --- | --- |
| Baseline slots decoded | 39 / 39 |
| Auto slots decoded | 119 / 119 (hit rate 0.999) |
| Period, phase sigma | 29.9992 s, 18 ms |
| Retunes / errors / slips / drops / restarts | 235 / 0 / 0 / 0 / 0 |
| 1090 MHz buffer share | 0.959 over the hour; `adsb_5m` 0.977 locked, 0.758 lowest (VERIFY) |
| Feeder `aircraft.json` lag | 1.0 s max, 0.04 s mean |
| Feeder message rate | about 306 msg/min, up to 12 aircraft |

### Rust build, shutters closed (22:28 to 23:02 UTC)

Same add-on options, swapped by image tag:

| | Value |
| --- | --- |
| Slots | 65 hits, 1 miss (98.4 %); locked 67 of 69 snapshots, VERIFY 2 |
| Period, phase sigma | 29.9991 s, 18.0 ms |
| Retune errors / slips / drops / restarts / rtl_tcp refusals | 0 / 0 / 0 / 0 / 0 |
| `adsb_5m` | 0.944 mean, 0.759 lowest (VERIFY) |
| Feeder `aircraft.json` lag | 0.8 s max |

The single miss is consistent with the closed shutters.

### ADS-B rate at night (22:07 to 22:24 UTC, shutters closed)

C and Rust alternated in 3 min windows, twice each. readsb's accepted
messages per minute:

| Build | Minutes |
| --- | --- |
| C | 5, 96, 97, 228, 485, 14 |
| Rust | 15, 7, 2, 1, 5, 39 |

The noise floor (-28.6 dBFS) and the preamble rate (2.1 M/min) were the same
for both. Nearly all of C's messages fell in two windows that caught nearby
aircraft. Three further checks:

- 30 s of 1090 MHz IQ recorded with each image, with the add-on stopped,
  and decoded by readsb directly: 1 usable message each, noise -29.7 dBFS.
  There was no traffic, and the tuner setup is the same.
- Simulated weak Mode S, `adsb_only`, noise 3 to 16: the same accepted
  counts within 2 % (noise 8: C 497 + 287 repaired, Rust 496 + 291).
- Simulated weak Mode S while hopping (`auto`, noise 8): C decoded 2025 of
  2034 frames sent on 1090 (99.6 %), Rust 2013 of 2016 (99.9 %).

The night difference is traffic, not the Rust router. The daytime
interleave below confirms it on live hardware.

### ADS-B rate by day (2026-12-12 08:00 to 09:04 UTC, shutters open)

The add-on installed from the repository (0.1.2) ran the C rollback image and
its own Rust image alternately: 6 rounds of C then Rust, each image measured
for 4 minutes after a 70 s settle, only the image tag swapped between
windows. Messages are readsb's `last1min` total per minute (accepted plus
repaired):

| Round | C, 4 min | Rust, 4 min |
| --- | --- | --- |
| 1 | 2069 | 2653 |
| 2 | 413 | 387 |
| 3 | 1459 | 1035 |
| 4 | 199 | 94 |
| 5 | 1558 | 431 |
| 6 | 148 | 1774 |
| **Total (24 min)** | **5846 (244/min)** | **6374 (266/min)** |

| | C | Rust |
| --- | --- | --- |
| Aircraft seen in the last 60 s (mean) | 1.9 | 1.8 |
| Noise floor | -27.7 to -28.1 dBFS | -27.8 to -28.3 dBFS |
| Mode S preambles | ~2.0 M/min | ~2.0 M/min |
| Hopper state | locked throughout | locked throughout |
| 433 misses | 1 (round 2) | 0 |
| 1090 duty, 5 min | 0.967 to 0.978 | 0.977 to 0.981 |

Single rounds swing by a factor of 10 with the one or two aircraft in range,
in both directions, so only the totals are compared: Rust received 9 % more
than C over the same hour. The feeder, which relays the Rust add-on's Beast
output, held about 45,000 messages on the same morning. The night gap was
traffic; there is no ADS-B regression in the Rust build.

## Deviations from the plan

| Plan | Now | Why |
|---|---|---|
| `settle_buffers` 4, `t_switch` 60 ms | 2 buffers, 100 ms initial | Bench above. |
| `burst_ms` 400 | 150 | Measured 118.7 ms. |
| `n_lost` floor 6 slots | 16 slots | The plan's own test row "12 consecutive misses then resume, reacquires without SEARCH" cannot pass with a floor of 6 once the hit rate is high. Tracking longer costs little (windows grow on their own) while SEARCH parks the radio on 433. |
| B from 20 min live `rtl433_only` per variant | Offline decode of recordings | Same RF for every variant and half the ADS-B downtime. The live `rtl433_only` baseline is repeated in the acceptance run (M7). |
| C11 + CMake (4.2) | Rust workspace (see the Rust note in 4.2) | Requested change of language; module names map one-to-one (`sched.c` → `scheduler.rs`). |
| Clock slaving in `sink_pipe.c` | `clockslave.rs`, applied by the router | The router knows which buffers are padding, so corrections happen where they cost nothing. |
| `sink_pipe.c`, `sink_rtltcp.c` | `sink.rs` (writer thread) and `rtltcp.rs` (server) | Both sinks are the same writer; only the output differs. |
| libmosquitto, cJSON, poll loop | rumqttc, serde_json, 10 ms control loop with per-source threads | Pure-Rust crates, no extra C runtime libraries; the loop never blocks on I/O. |
| HTTP on all interfaces | `http.bind` 127.0.0.1 by default; the add-on sets 0.0.0.0 on its internal network | Review finding: the status endpoint should not be exposed by default. |
| Image runs as root | unprivileged user in the Docker image; the HA add-on stays root | The Supervisor maps `/data` and the USB node with root ownership. |
| e2e: lock within 60 s, 120 s run | lock within 100 s (12 periods), 240 s run | Five hits at 30 % simulated misses take 57 s on average at an 8 s period, so 60 s fails about half the runs; the longer run gives enough slots after lock for the 0.95 ratio. |
| Sim period 8 s with `period_min_s` 8 | e2e sets `period_min_s` 4 | rtl_433 delivers decodes on 68 ms block boundaries, so the observed period is 7.99 s, just under the bound. |
| Local add-on built from source on the host (M8) | Add-on repository (`repository.yaml`, `sdr_hopper/`) with prebuilt `ghcr.io/cyrinux/sdr-hopper-{arch}` images; `tools/stage-addon.sh` keeps the local build | Installing from the store needs no 20 min build on a Pi, and a failed build can no longer leave the dongle idle. |
| rtl_tcp server accepts any local client | Only the rtl_433 process the daemon spawned (4-tuple + /proc owner check), one client per spawn, 1 s write timeout | Review finding: a stalled or foreign client could block the 433 writer and shutdown. |
