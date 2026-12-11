# SDR Hopper

One RTL-SDR dongle, two receivers. readsb decodes ADS-B on 1090 MHz nearly
all the time; rtl_433 receives a 433.92 MHz sensor that transmits on a fixed
period. The add-on learns that period from the decodes and retunes to 433 MHz
only for about a second around each predicted transmission.

## Setup

1. Stop every other add-on that opens the dongle (ADS-B feeders, rtl_433).
2. Set `track` to the rtl_433 `model` and `id` of your sensor (as shown in
   rtl_433's JSON output; `id` is optional, and a new id after a battery
   change is adopted automatically), and `rtl433.protocols` to its protocol number
   (empty means rtl_433's defaults). Several sensors are supported (up to 8).
   In `auto` mode the add-on refuses to start without a `track` entry.
3. Optional: set `rtl433.mqtt_base` to the topic base your rtl_433 add-on
   used (for example `rtl_433/<hostname>`) so existing Home Assistant
   entities keep updating.
4. Start the add-on. It parks on 433 MHz until every required sensor is
   locked (a few periods), then hops.

The add-on uses the Mosquitto add-on automatically when `mqtt.host` is empty,
and the Home Assistant location for readsb when `readsb.lat`/`lon` are empty.

## Outputs

- Beast on port 30005 of the add-on's hostname for feeders (dump1090 `--net-only`
  with a netcat import, PiAware, FR24, ...).
- `http://<hostname>:8080/data/aircraft.json`, `/status`, `/healthz`.

The hostname is shown on the add-on's Info page: `<repository hash>-sdr-hopper`
when installed from the repository, `local-sdr-hopper` for a local build.
- rtl_433 events on `<mqtt_base>/events` exactly as the rtl_433 add-on.
- Home Assistant device "SDR Hopper": mode, duty, period, hit rate, last
  decode age, and a select to force `adsb_only` or `rtl433_only`.

See the project README for every option and for troubleshooting.
