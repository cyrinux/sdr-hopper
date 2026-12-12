# Changelog

All notable changes are listed here. The format follows Keep a Changelog and
the project uses semantic versioning.

## [Unreleased]

## [0.2.0] - 2026-12-12

- Web map: the images bundle tar1090 (pinned commit, updated by Renovate),
  served by the daemon from `http.web_dir` next to readsb's data files. The
  add-on enables it and exposes it through Home Assistant ingress as the
  "Avions" panel. Default base layer CARTO dark, ESRI as alternatives;
  OpenStreetMap is never the default (its tile servers block these pages).
  The aircraft database (tar1090-db) is not bundled: it carries no licence.
  Its requests are answered by empty stand-in files, so the map logs no
  404s or console errors for it.
- `/data/` also serves `aircraft.binCraft.zst`, `outline.json` and
  `history_<n>.json` for the map.
- Sensor ids: a `track` entry is keyed by model and channel. It follows the
  configured id, or the first id heard without one, and adopts a new id on
  the same model/channel once the followed one has been silent for 4
  periods and the new one has been heard twice (battery change). The
  learned period is kept, and the followed id is saved across restarts.
- `matched_id` in `/status` and as a Home Assistant sensor.
- Behaviour change: a `track` entry without `id` no longer accepts every id
  of its model; it follows the first one heard.

## [0.1.2] - 2026-12-11

- Cargo.lock: the 0.1.1 bump left the rtlsdr-ffi workspace crate at 0.1.0,
  so every `--locked` build (CI and the release image) failed; refreshed.
- Add-on: dropped `boot` and `startup` (defaults) and the obsolete
  `watchdog` key; the image's Docker HEALTHCHECK on /healthz takes over.
- v0.1.1 published no images; use 0.1.2.

## [0.1.1] - 2026-12-11

- Release workflow: the binary extraction step pulled `<version>-<arch>-<arch>`
  and failed, which cancelled the other architecture; fixed, and the matrix no
  longer fails fast.
- Image tags: `latest` now carries the architecture suffix, so the amd64 and
  arm64 jobs no longer overwrite each other.
- v0.1.0 published no add-on images; use 0.1.1.

## [0.1.0] - 2026-12-11

First release.

- Daemon owning one RTL-SDR at 2.4 Msps: whole-buffer router, readsb on a
  stdin pipe with 1:1 padding and clock slaving, rtl_433 over a loopback
  rtl_tcp server through a 145-tap decimate-by-10 FIR.
- Lattice learner (least-squares acquisition, 2-state Kalman tracking,
  verification dwells) and a scheduler for up to 8 devices with duty caps.
- Tuner thread with timed retunes and an EMA of switch time.
- State persistence with tentative resume after restarts.
- HTTP status, health and readsb JSON; MQTT status, availability, Home
  Assistant discovery and a mode override.
- Simulated radio, IQ recording and replay, retune bench.
- Home Assistant local add-on that builds from source and takes MQTT
  from the Supervisor.
- Written in Rust: lock-free rings between the USB callback and writer
  threads, `unsafe` confined to the librtlsdr binding crate.
- Hardening: HTTP binds 127.0.0.1 by default (`http.bind`), no CORS unless
  `http.cors_origin` is set, slow HTTP clients cannot stall the control
  loop; decoders run with a default signal mask and a scrubbed environment;
  SIGTERM stops everything within 4 s; dongle loss exits with status 2;
  MQTT host and topic base are validated against rtl_433 option injection;
  the saved state is bounds-checked on load; the rtl_tcp server accepts
  only the rtl_433 process it spawned and drops clients that stop reading;
  shutdown has one 3.5 s deadline with an exit watchdog, so a wedged USB
  device cannot hold the process; /healthz answers even under a connection
  flood and turns red when the control loop stops publishing.
- Docker image with rtl-sdr-blog, readsb and rtl_433 built from pinned
  releases, running unprivileged with a health check; CI with clippy,
  rustfmt, tests on amd64 and arm64, an 80 % coverage gate on the core
  modules and a simulated end-to-end run, actions pinned by commit.
