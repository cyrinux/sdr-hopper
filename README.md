<p align="center">
  <img src="docs/logo.svg" alt="sdr-hopper: one antenna hopping between aircraft (1090 MHz) and a weather station (433 MHz)" width="420">
</p>

# sdr-hopper

[![ci](https://github.com/cyrinux/sdr-hopper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cyrinux/sdr-hopper/actions/workflows/ci.yml)
[![coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fcyrinux%2Fsdr-hopper%2Fbadges%2Fcoverage.json)](https://github.com/cyrinux/sdr-hopper/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/cyrinux/sdr-hopper?sort=semver)](https://github.com/cyrinux/sdr-hopper/releases)
[![license](https://img.shields.io/github/license/cyrinux/sdr-hopper)](LICENSE)

One RTL-SDR dongle, two receivers. [readsb](https://github.com/wiedehopf/readsb)
decodes ADS-B on 1090 MHz about 95 % of the time, and
[rtl_433](https://github.com/merbanan/rtl_433) receives a 433.92 MHz sensor
that transmits on a fixed period. sdr-hopper learns that period from the
decodes and retunes to 433 MHz only for a few hundred milliseconds around
each predicted transmission.

Hourly time-sharing loses most sensor readings or most of the ADS-B time.
With hopping, every transmission is received once the sensor is locked, and
ADS-B stays on for more than 90 % of the time.

```
 RTL-SDR 2.4 Msps ──► router ──┬─► readsb (stdin, UC8; gaps padded 1:1) ──► Beast :30005, aircraft.json
   ▲                           └─► FIR ÷10 ─► rtl_tcp :loopback ─► rtl_433 ─► MQTT, JSON stdout
   │                                                                  │
   └──────── tuner thread ◄── scheduler ◄── learner ◄── decode times ─┘
```

Both decoders are unmodified upstream binaries running as child processes.

## How it works

- **Router.** Every 32 KiB USB buffer (6.8 ms) goes to exactly one decoder. A
  buffer routed to 433 MHz is replaced, for readsb, by the same number of
  silent samples, so readsb's sample clock stays real time and its timestamps
  stay right. For rtl_433 the buffer is decimated to 240 kSps; while the radio
  is on 1090 MHz rtl_433 gets low-level noise.
- **Learner.** While searching, the radio stays on 433 MHz. After 5 decodes
  that fit a lattice `t = phi + k·P`, a 2-state Kalman filter tracks phase and
  period. Each predicted window is `[phi − latency − burst − margin, phi −
  latency + margin]`, and the margin follows the filter's uncertainty (0.25 s
  to 3 s). Missed slots widen the margin; after many misses the device returns
  to search. A periodic verification dwell guards against locking on a
  multiple of the true period.
- **Scheduler.** Merges the windows of up to 8 devices, enforces
  `max_433_duty` and `min_1090_duty`, and hands the wanted band to a tuner
  thread that does the blocking retune (60 to 90 ms on an R820T).
- **Persistence.** The learned lattice is saved to `state_file`. After a
  restart of less than a day it is reused as *tentative*, so tracking resumes
  at the next slot.

[docs/design.md](docs/design.md) has the details, and
[docs/measurements.md](docs/measurements.md) has the bench numbers that set
the defaults.

## Home Assistant add-on

This repository is a Home Assistant add-on repository with prebuilt images
for aarch64 and amd64:

[![Add the repository to Home Assistant](https://my.home-assistant.io/badges/supervisor_add_addon_repository.svg)](https://my.home-assistant.io/redirect/supervisor_add_addon_repository/?repository_url=https%3A%2F%2Fgithub.com%2Fcyrinux%2Fsdr-hopper)

Or add `https://github.com/cyrinux/sdr-hopper` under Settings > Add-ons >
Add-on store > Repositories. Install **SDR Hopper**, set `track` to your
sensor, stop any other add-on that opens the dongle, and start it. When
`mqtt.host` is empty, MQTT comes from the Mosquitto add-on through the
Supervisor. When `readsb.lat`/`lon` are empty, readsb uses the Home
Assistant location. Feeders read Beast from port 30005 of the add-on's
hostname (shown on its Info page, `<repository hash>-sdr-hopper`). See
[sdr_hopper/DOCS.md](sdr_hopper/DOCS.md).

To build the add-on from source on the host instead (development):

```sh
tools/stage-addon.sh /tmp/sdr_hopper      # then copy /tmp/sdr_hopper to /addons/sdr_hopper
```

## Build and run

Requirements: Rust 1.85 or later and librtlsdr (rtl-sdr-blog or osmocom).
Running it also needs readsb and rtl_433 in `PATH`.

```sh
cargo test --release                       # unit, simulation and process tests
cargo build --release                      # links librtlsdr (RTLSDR_LIB_DIR, RTLSDR_STATIC=1)
target/release/sdr-hopper --config config.json
```

`cargo build --no-default-features` builds without librtlsdr; only the
`sim:` and `file:` radios are available then. `tools/coverage.sh 80` is the
coverage gate CI runs (cargo-llvm-cov). `nix-shell` provides everything.

Docker: `docker build -f docker/Dockerfile -t sdr-hopper .` builds
rtl-sdr-blog, readsb, rtl_433 and sdr-hopper on Debian bookworm. It runs as
an unprivileged user (`sdrh`, group `plugdev`) with a HEALTHCHECK on
`/healthz`. Run it with `--device /dev/bus/usb/<bus>/<dev>` (plus
`--group-add <gid>` if the node is not group plugdev) and a config mounted at
`/etc/sdr-hopper/config.json`.

Command line:

```
sdr-hopper --config <file> [--radio rtlsdr|sim:<opts>|file:<prefix>]
           [--bench-retune N] [--record <spec> --out <prefix>] [--version]
```

- `--radio sim:period=8,jitter=0.02,miss=0.1` runs without hardware. A
  simulated radio sends synthetic sensor bursts and Mode S frames. This is
  what `tests/e2e_sim.sh` uses.
- `--bench-retune 200` measures retune time and settling on your dongle.
- `--record 1090:10s,433:65s --out cap` records raw IQ plus a JSON sidecar.

`SIGHUP` saves the state, and `SIGTERM` stops cleanly.

## Configuration

JSON. Unknown keys and out-of-range values are rejected at start. Every key
is optional; the defaults are in `src/defaults.rs`.

```json
{
  "mode": "auto",
  "radio":   { "device": 0, "ppm": 0, "gain_1090": "max", "gain_433": "auto",
               "freq_1090": 1090000000, "freq_433": 433920000, "bias_tee": false,
               "settle_buffers": 2, "clock_slip_ms": 250 },
  "readsb":  { "enabled": true, "beast_port": 30005, "lat": null, "lon": null,
               "json_dir": "/run/readsb", "extra_args": [] },
  "rtl433":  { "protocols": [215], "convert": "si", "digital_gain": 3.0,
               "filler": "noise", "mqtt_base": "", "extra_args": [] },
  "mqtt":    { "host": "", "port": 1883, "username": "", "password": "",
               "status_topic": "sdr_hopper", "discovery": true,
               "discovery_prefix": "homeassistant" },
  "track":   [ { "model": "Emax-W6", "id": 1428, "burst_ms": 150, "required": true } ],
  "learner": { "period_min_s": 8, "period_max_s": 300, "acq_hits": 5,
               "acq_sigma_s": 0.15, "margin_min_s": 0.25, "margin_max_s": 3.0,
               "latency_ms": 100, "max_433_duty": 0.10, "min_1090_duty": 0.90,
               "search_max_s": 600, "search_retry_s": 900,
               "verify_every_s": 21600, "state_max_age_s": 86400 },
  "http":    { "port": 8080, "bind": "127.0.0.1", "cors_origin": "", "web_dir": "" },
  "state_file": "/data/state.json",
  "log_level": "info"
}
```

| Key | Meaning |
|---|---|
| `mode` | `auto` hops. `adsb_only` and `rtl433_only` park the radio on one band. |
| `radio.gain_*` | `"auto"` (tuner AGC), `"max"`, or a gain in dB (nearest supported step). |
| `radio.settle_buffers` | Buffers discarded after each retune (6.8 ms each). |
| `radio.clock_slip_ms` | Largest drift of readsb's sample clock from real time before it is corrected. |
| `rtl433.mqtt_base` | rtl_433 MQTT base topic. Empty means rtl_433's default `rtl_433/<hostname>`. |
| `rtl433.digital_gain` | Gain applied after decimation (rtl_433 expects full-scale bursts). |
| `track[]` | `model` exactly as rtl_433 prints it in JSON, with optional `id` and `channel`, and `burst_ms`, the burst length. A sensor with `required: false` does not hold the radio in search. See [Sensor ids](#sensor-ids). |
| `learner.latency_ms` | Time from the end of a burst to its decode reaching the daemon. |
| `learner.max_433_duty`, `min_1090_duty` | Caps on time away from ADS-B. Margins shrink to fit. |
| `mqtt.host` | Empty disables the daemon's own MQTT client and rtl_433's MQTT output. |

MQTT credentials go to rtl_433 through its environment, never its command
line.

### Sensor ids

Many sensors, the Emax-W6 among them, pick a new random `id` when their
batteries are changed. A `track` entry is therefore keyed by `model` (and
`channel`, when set); the `id` only says which sensor to follow first:

- With `id`, that sensor is followed. Without it, the first id heard on that
  model and channel is followed, so a neighbour's sensor of the same model
  does not mix its bursts into the learner.
- Another id on the same model and channel is ignored while the followed one
  is alive. When the followed id has been silent for 4 periods (at least
  2 minutes, 10 minutes if the period is unknown) and the same new id is
  heard twice in a row, the new id is adopted. The learned period is kept,
  and the new phase is acquired again.
- The followed id is shown as `matched_id` in `/status` and in Home
  Assistant, and saved in the state file across restarts. Entity names keep
  the configured id, so they do not change after an adoption. rtl_433's own
  MQTT topics and entities do include the new id; rename those in Home
  Assistant if needed.

## Status

- `GET /status` returns the mode, the 5-minute duty per band, radio counters
  (retunes, errors, clock slips, dropped buffers), each tracked device (state,
  followed id, period, margin, hits, misses, last decode age) and the child
  processes.
- `GET /healthz` returns 200 while samples are flowing and both decoders are
  running, otherwise 503.
- `GET /data/aircraft.json`, `aircraft.binCraft.zst`, `receiver.json`,
  `stats.json`, `outline.json` and `history_<n>.json` serve the readsb files.
- `GET /` and below serve the static files of `http.web_dir` when it is set:
  the images bundle the tar1090 map in `/usr/share/tar1090/html` (default
  layer CARTO dark; OpenStreetMap tiles are blocked for such pages). The map
  only uses relative URLs, so it also works behind a path prefix such as Home
  Assistant ingress, which the add-on enables (panel "Avions").
- MQTT: the retained status on `<status_topic>/status`, `online`/`offline` on
  `<status_topic>/availability`, and Home Assistant discovery for a "SDR
  Hopper" device with a mode select (`<status_topic>/cmd/mode`).

## Limits

- Only for sensors with a fixed transmit period (most weather stations and
  thermometers). Event-driven devices such as door contacts and remotes are
  only received while searching or when `mode` is `rtl433_only`.
- MLAT: Beast timestamps stay coherent, but about 5 % of the time is spent on
  433 MHz and every clock slip resets the MLAT clock.
- Tested on an R820T (RTL-SDR Blog V3 class) dongle on a Raspberry Pi 5.

## Licence

GPL-3.0-or-later. The Docker image also contains readsb (GPL-3.0-or-later),
rtl_433 (GPL-2.0-or-later) and librtlsdr (GPL-2.0-or-later), built from the
upstream tags listed in `/usr/share/licenses/SOURCES`.
