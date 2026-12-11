# Changelog

All notable changes are listed here. The format follows Keep a Changelog and
the project uses semantic versioning.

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
- Hardening: the status server runs on its own thread, binds 127.0.0.1 by
  default (`http.bind`) and sends no CORS header unless `http.cors_origin`
  is set; decoders start with a default signal mask and without Supervisor
  or inherited MQTT credentials; SIGTERM stops everything within 4 s; a
  lost dongle exits with status 2; MQTT host and topic prefixes are
  validated against rtl_433 option injection; the saved state is
  bounds-checked; the add-on entry point keeps JSON out of `echo`.
- Generic defaults: no tracked sensor and rtl_433's default decoders.
- Docker image with rtl-sdr-blog, readsb and rtl_433 built from source;
  running unprivileged with a health check. CI with unit and process tests,
  sanitizers, an 80 % coverage gate, a simulated end-to-end run and a
  run.sh test; actions pinned by commit.
