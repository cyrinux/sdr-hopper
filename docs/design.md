# Design

This document describes how sdr-hopper shares one RTL-SDR between readsb and
rtl_433. The numbers that set the defaults are in
[measurements.md](measurements.md).

## 1. Overview

```
 USB thread                 router (per 32 KiB buffer, never blocks)
 rtlsdr_read_async ───────► R1090: buffer → readsb ring;  filler → rtl_433 ring
                            BLANK: padding → readsb;      filler → rtl_433
                            R433:  padding → readsb;      FIR ÷10 → rtl_433
 writer threads             ring → readsb stdin pipe, ring → rtl_tcp client socket
 control loop (10 ms)       rtl_433 decodes (line thread), child supervision,
                            status snapshot for HTTP, MQTT override, signals
 tuner thread               blocking retune when the scheduler wants another band
```

Source map (Rust): `router.rs`, `clockslave.rs`, `fir.rs`, `filler.rs` (data
path); `sink.rs`, `rtltcp.rs`, `child.rs` (decoders); `acquire.rs`,
`learner.rs`, `scheduler.rs`, `state.rs` (prediction); `tuner.rs`, `radio/`
(hardware and simulation); `app/`, `http.rs`, `mqtt.rs`, `status.rs`
(process). The only `unsafe` code is the librtlsdr binding in
`crates/rtlsdr-ffi`; every other crate is `#![forbid(unsafe_code)]`.

Threads: the USB callback runs on the reader thread librtlsdr calls back on;
it pushes into lock-free SPSC rings (rtrb) and never allocates or blocks.
Each sink has a writer thread, rtl_433 stdout has a line reader thread, HTTP
requests are served on their own threads from a published snapshot, and the
control loop ticks every 10 ms. There is no async runtime.

## 2. Data path details

### 2.1 Radio

| Item | Value |
|---|---|
| Sample rate | 2 400 000, set once, never changed |
| USB transfer | `rtlsdr_read_async(dev, cb, ctx, 15, 32768)` |
| 1090 tuning | 1 090 000 000 Hz, manual gain, default max (49.6 dB), option `radio.gain_1090` |
| 433 tuning | 433 920 000 Hz, tuner AGC (`rtlsdr_set_tuner_gain_mode(dev, 0)`), same as rtl_433's default; option `radio.gain_433` (`"auto"` or dB) |
| ppm | `radio.ppm`, default 0 |
| Bias tee | `radio.bias_tee`, default false |

Hop sequence (tuner thread, both directions):

1. Set route to `BLANK` (takes effect on the next USB buffer).
2. `rtlsdr_set_tuner_gain_mode` / `rtlsdr_set_tuner_gain` for the target band,
   then `rtlsdr_set_center_freq`. Time the call.
3. Read the USB buffer counter `c`; set route to the target (`R433` or `R1090`)
   effective from buffer `c + settle_buffers` (default 2 = 14 ms: one buffer of
   uncertainty plus one of margin; on an R820T the new band is settled before
   the call returns, see measurements.md).
4. `t_switch` = EMA of (call duration + settle); initial 100 ms. The scheduler
   starts a hop `t_switch` before the window must be open.

If `rtlsdr_set_center_freq` fails, retry once, then stay on/return to 1090 and
count `retune_errors`.

### 2.2 Router (runs in the USB callback, per whole buffer, never blocks)

| Route | To readsb ring | To rtl_433 ring |
|---|---|---|
| `R1090` | the buffer | filler, 1638 or 1639 samples (keeps the /10 phase) |
| `BLANK` | padding (127,127) | filler |
| `R433` | padding (127,127) | decimated buffer |

Rings are single-producer single-consumer byte rings (readsb 8 MiB, rtl_433
1 MiB), drained by one writer thread each with blocking `write`. On overflow
the whole buffer is dropped and counted (`dropped_1090`, `dropped_433`). The
readsb pipe is enlarged with `fcntl(F_SETPIPE_SZ, 1 MiB)`.

### 2.3 Decimator (2.4 Msps to 240 kSps)

- 145-tap Kaiser-windowed sinc (beta 5.65), cutoff 120 kHz, computed in double
  at start-up and stored as Q15 `int16`. Target: less than 0.5 dB ripple to
  90 kHz, at least 55 dB rejection from 150 kHz (first alias edge).
- Polyphase decimate-by-10: only output samples are computed; history and phase
  persist across buffers. Input is `u8 - 127.5` handled as `2*u8 - 255`.
- Output: `clamp(round(127.5 + g * y))` with `g = rtl433.digital_gain`,
  default 3.0. Averaging lowers the noise RMS by about sqrt(10); a gain of 3
  restores the noise to the same number of LSBs, so 8-bit requantisation costs
  nothing and weak signals sit about 10 dB higher against rtl_433's fixed
  detection level. FSK tolerates the clipping this causes on strong signals.
- Filler for rtl_433 outside windows: pseudo-random noise (xorshift, sum of two
  uniforms) with RMS matched to the lowest block RMS seen in the last 8 windows
  (initial 4 LSB). It keeps rtl_433's noise estimator stationary, which matters
  once `-Y autolevel` is used. With default levels a silence-to-noise step
  made no difference, so
  `rtl433.filler` = `"noise"` (default) or `"silence"`.
- Cost: 145 x 2 x 240 000 = 70 M multiply-adds per second, only while on 433.

### 2.4 Keeping readsb's clock on the wall clock

The router tracks `err = samples_written/2.4e6 - (mono_now - t0)`.
When `|err| > radio.clock_slip_ms` (default 250 ms), at the next `BLANK`/`R433`
buffer it writes extra padding (if behind) or skips padding buffers (if ahead)
until `|err| < 1` buffer. With hopping disabled it does the same between two
`R1090` buffers. Each correction is one discontinuity in the 12 MHz timestamps;
at 50 ppm that is one per 83 minutes. Counter `clock_slips` in the status.

### 2.5 Child command lines

readsb (stdin = pipe from the daemon, stderr forwarded to the log with a prefix):

```
readsb --device-type ifile --ifile - --iformat UC8 \
       --net --net-bo-port 30005 \
       --write-json /run/readsb --write-json-every 1 \
       --lat <lat> --lon <lon> --quiet
```

No `--gain`, `--throttle`, `--net-connector`. Extra args via `readsb.extra_args`.
Build: `make -j4 DISABLE_INTERACTIVE=yes` with `RTLSDR` unset, so readsb needs
no SDR library.

rtl_433 (stdout = pipe to the daemon, `MQTT_USERNAME`/`MQTT_PASSWORD` in env):

```
rtl_433 -d rtl_tcp:127.0.0.1:<port> -f 433.92M -s 240k -b 32768 \
        -R 215 -C si \
        -F "mqtt://<host>:<port>,retain=0" \
        -F json
```

`-R` is repeated per entry of `rtl433.protocols` (empty list: rtl_433 defaults).
`,base=...` is added from `rtl433.mqtt_base` when set; otherwise rtl_433's own
default (`rtl_433/<hostname>`) applies.
No `-M` option: it is global, and changing `time` would change the MQTT payload.
Extra args via `rtl433.extra_args` (for example `["-Y","autolevel"]`).

The daemon listens on `127.0.0.1:0`, spawns rtl_433 with the chosen port, and
accepts exactly one client. Both children are restarted on exit with backoff
1, 2, 4 ... 30 s; the daemon exits non-zero if a child fails 10 times in a row.

### 2.6 Latency budget (433 path)

USB buffer 7 ms + ring/TCP under 5 ms + rtl_433 block 68 ms (32768 bytes at
480 kB/s) + end-of-packet detection about 10 ms: `L` = 0.10 s nominal, jitter
about +/- 0.04 s. Option `learner.latency_ms`, default 100.

---

## 3. Learner and scheduler

All times are `CLOCK_MONOTONIC` seconds as `double`. The learner and scheduler
are pure modules: time and events are passed in, no I/O, so they are unit-tested
with synthetic streams.

### 3.1 Inputs

An event is a JSON line from rtl_433 whose `model` and `id` (and `channel` if
configured) match an entry of `track[]`; its timestamp `z` is the arrival time
of the line. Events from other devices are counted but ignored. Events for the
same device within `min(2 s, period_min/2)` of the previous one are duplicates.
`z` is an arrival time: the burst occupied `[z - L - D, z - L]` on air, with
`D` = `track[].burst_ms` (default 150).

### 3.2 Acquisition (SEARCH mode, radio parked on 433)

Keep the last 16 arrivals per device. When at least `acq_hits` (default 5)
exist:

```
d_min = smallest consecutive interval
for k = 1 .. floor(d_min / period_min):          # largest period first
    P = d_min / k
    repeat 2 times:
        n_i = round((t_i - t_0) / P)             # integer slot index
        (phi, P) = least-squares line fit of t_i against n_i
    r_i = t_i - (phi + n_i * P);  sigma = rms(r_i)
    if sigma <= acq_sigma (0.15 s) and max|r_i| <= 3*acq_sigma
       and period_min <= P <= period_max:
        accept (P, phi, sigma, span = n_last - n_0); break
if nothing accepted: keep collecting
```

Every true interval is a multiple of the true period, so the true period is
`d_min / k` for some k; taking the largest fitting candidate returns it unless
all observed intervals happen to be multiples of 2P (handled in 3.5).

Fast relock: if a previous period `P_old` is known (from LOST or from
`state.json`), two arrivals whose interval is within 0.2 s of a multiple of
`P_old` are enough.

Search bounds: after `search_max_s` (600) without lock, go to BACKOFF (1090
only) for `search_retry_s` (900), then search again. A dead sensor therefore
costs at most 40 % ADS-B time, configurable.

### 3.3 Tracking (LOCKED mode): 2-state Kalman filter, phase and period

```
state x = [phi, P]      phi = predicted arrival time of the next slot
cov   C (2x2)
init: sr = max(sigma, 0.03);  C = [[sr^2, 0], [0, (2*sr/span)^2]];  phi += P
      until phi > now

per slot, after its window closed:
    if hit with arrival z:
        y = z - phi;  S = C[0][0] + sm^2
        K = [C[0][0], C[1][0]] / S
        phi += K[0]*y;  P += K[1]*y;  C = (I - K*H) * C        # H = [1, 0]
        sm = clamp(0.9*sm + 0.1*1.25*|y|, 0.02, 0.20)          # sm starts at 0.05
        hits++; consec_miss = 0; hit_rate = 0.98*hit_rate + 0.02
    else:
        misses++; consec_miss++; hit_rate = 0.98*hit_rate
    # predict next slot
    phi += P
    C = F*C*F' + Q      # F = [[1,1],[0,1]],  Q = diag(0.01^2, (3e-6*P)^2)
```

A missed slot only predicts, so the uncertainty and therefore the window grow
by themselves through a run of misses.

Window for the next slot:

```
m     = clamp(4 * sqrt(C[0][0] + sm^2), margin_min (0.25 s), margin_max (3.0 s))
open  = phi - L - D - m          # radio tuned and settled from here
close = phi - L + m + 0.03       # radio may leave here
hop to 433 starts at open - t_switch; hop back starts at close
hit deadline for attribution: close + L + 0.15
```

Early return: as soon as the tracked event arrives, hop back at once.

Duty cap: `(close - open + 2*t_switch) / P <= max_433_duty` (default 0.10);
if exceeded, `m` is reduced to fit. `min_1090_duty` is the same limit expressed
the other way; the stricter of the two applies.

Lost: `consec_miss >= n_lost`, where
`n_lost = clamp(ceil(ln(1e-6) / ln(1 - hit_rate)), 16, 40)` (39 at a 30 % hit
rate), or a hit with `|y| > m` three times in a row. Then SEARCH, keeping
`P_old` for fast relock.

With `P = 30`, `D = 0.15`, `m = 0.25`, `t_switch = 0.1`: 0.88 s per slot at
worst, 2.9 % on 433, 97.1 % on 1090; less with early return.

### 3.4 State machine

```
            acq ok                    n_lost misses
 SEARCH ---------------> LOCKED ----------------------> SEARCH
   | search_max_s           | every verify_every_s
   v                        v
 BACKOFF --retry--> SEARCH  VERIFY (stay on 433 for 2.2*P, then LOCKED or SEARCH)

 start with fresh state.json --> TENTATIVE --hit--> LOCKED
                                           --6 misses--> SEARCH
 overrides (MQTT/HTTP/config): AUTO | ADSB_ONLY | RTL433_ONLY
```

### 3.5 VERIFY (guards against locking on a multiple of the true period)

Every `verify_every_s` (default 21600) and once 5 minutes after each new lock,
stay on 433 for `2.2 * P`. A tracked event more than `m` away from every
lattice point means the lattice is wrong: drop to SEARCH with `P_old` cleared.
Cost at P = 30 s: 66 s per 6 h, 0.3 %.

### 3.6 Several devices

`track[]` holds up to 8 devices, one tracker each. The scheduler takes the union
of their windows and merges two windows closer than `2*t_switch + 0.2 s`. SEARCH
is entered while any device with `required: true` is unlocked. The duty cap
applies to the union; when it binds, margins shrink proportionally.

### 3.7 Persistence

`/data/state.json`, written atomically (temp + rename) every 10 minutes and on
SIGTERM: per device `P`, `phi` as Unix time, `C`, `sm`, `hit_rate`, save time.
On start, if `age <= state_max_age_s` (86400): `C[0][0] += (20e-6 * age)^2`,
advance `phi` by whole periods past now, and enter TENTATIVE if
`4*sqrt(C[0][0]) <= margin_max`, else SEARCH with `P_old` set.
