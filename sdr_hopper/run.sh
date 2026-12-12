#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Home Assistant add-on entry point: merge /data/options.json with the MQTT
# service and the home location from the Supervisor, then start the daemon.
# JSON only ever flows through files and jq, never through echo, so option
# values with backslashes, quotes or newlines survive intact.
set -eu
OPT=${SDRH_OPTIONS:-/data/options.json}
CFG=${SDRH_CONFIG:-/run/sdr-hopper.json}
TMP=${SDRH_TMP:-/run/sdr-hopper.d}
API=${SDRH_SUPERVISOR:-http://supervisor}

log() { printf '%s run.sh: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >&2; }

umask 077
mkdir -p "$TMP"
# Never leave the token or the MQTT credentials behind, whatever fails.
trap 'rm -f "$TMP/auth" "$TMP/svc.json" "$TMP/loc.json"' EXIT
# dash and busybox ash skip the EXIT trap on a fatal signal: turn those
# into exits (add-on stopped during a Supervisor call).
trap 'exit 143' TERM
trap 'exit 130' INT
trap 'exit 129' HUP
jq -e 'type == "object"' "$OPT" > /dev/null || { log "$OPT is not a JSON object"; exit 1; }
printf '{}' > "$TMP/svc.json"
printf '{}' > "$TMP/loc.json"
if [ -n "${SUPERVISOR_TOKEN:-}" ]; then
    # The token goes to curl through a private file, not its argv.
    printf 'Authorization: Bearer %s\n' "$SUPERVISOR_TOKEN" > "$TMP/auth"
    if [ -z "$(jq -r '.mqtt.host // ""' "$OPT")" ]; then
        if curl -fsS -m 10 -H "@$TMP/auth" -o "$TMP/svc.json" "$API/services/mqtt"; then
            log "MQTT from the Supervisor service: $(jq -r '"\(.data.host):\(.data.port)"' "$TMP/svc.json")"
        else
            printf '{}' > "$TMP/svc.json"
            log "no MQTT service available; status and rtl_433 MQTT output disabled"
        fi
    fi
    if [ "$(jq -r '.readsb.lat // "null"' "$OPT")" = "null" ]; then
        curl -fsS -m 10 -H "@$TMP/auth" -o "$TMP/loc.json" "$API/core/api/config" \
            || printf '{}' > "$TMP/loc.json"
    fi
fi
jq --slurpfile s "$TMP/svc.json" --slurpfile l "$TMP/loc.json" '
    ($s[0].data // {}) as $m | ($l[0] // {}) as $h
    | if ($m.host // "") != "" then .mqtt += {host: $m.host, port: $m.port,
          username: ($m.username // ""), password: ($m.password // "")} else . end
    | if (.readsb.lat == null) and ($h.latitude != null) and ($h.longitude != null)
      then .readsb += {lat: $h.latitude, lon: $h.longitude} else . end
    | . + {state_file: "/data/state.json"}
    | .readsb.json_dir = "/run/readsb"
    | .http = ((.http // {}) + {bind: "0.0.0.0", port: 8080,
          web_dir: "/usr/share/tar1090/html"})' "$OPT" > "$CFG.new"
mv "$CFG.new" "$CFG"
rm -f "$TMP/svc.json" "$TMP/loc.json" "$TMP/auth"
[ -n "${SDRH_DRY_RUN:-}" ] && exit 0
unset SUPERVISOR_TOKEN HASSIO_TOKEN
exec sdr-hopper --config "$CFG"
