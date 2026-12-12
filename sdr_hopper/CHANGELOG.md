# Changelog

## 0.2.0

- New "Avions" sidebar panel: a tar1090 live map of what this dongle
  receives, through Home Assistant ingress. CARTO dark by default, ESRI as
  alternatives. No aircraft registration/type database (it has no licence).
- A tracked sensor that changes id after a battery change is followed
  automatically on the same model and channel; the learned timing is kept.
  The followed id shows as a new "matched id" sensor.
- Behaviour change: a `track` entry without `id` follows the first id
  heard instead of every id of that model.
- New add-on icon and logo.

## 0.1.2

- First version with published add-on images (0.1.0 and 0.1.1 builds failed).
- Health is checked by the image's Docker HEALTHCHECK instead of the
  Supervisor watchdog key. No daemon change.

## 0.1.1

- First version with published add-on images: the 0.1.0 image build failed.
- No behaviour change in the daemon.

## 0.1.0

First release.

- One RTL-SDR shared by readsb (ADS-B) and rtl_433, retuning to 433 MHz
  only around the predicted bursts of the tracked sensors.
- Beast output on port 30005, aircraft.json and status over HTTP.
- MQTT from the Mosquitto add-on, Home Assistant discovery for the
  hopper's own sensors, rtl_433 events on an unchanged topic base.
- Prebuilt images for aarch64 and amd64.
