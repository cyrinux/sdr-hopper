# Changelog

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
