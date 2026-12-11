#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Home Assistant add-on entry point: merge /data/options.json with the MQTT
# service and the home location from the Supervisor, then start the daemon.
set -eu
OPT=/data/options.json
CFG=/run/sdr-hopper.json
API=http://supervisor

log() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) run.sh: $*" >&2; }

cfg=$(cat "$OPT")
if [ -n "${SUPERVISOR_TOKEN:-}" ]; then
    if [ -z "$(echo "$cfg" | jq -r '.mqtt.host // ""')" ]; then
        if svc=$(curl -fsS -m 10 -H "Authorization: Bearer $SUPERVISOR_TOKEN" "$API/services/mqtt"); then
            cfg=$(echo "$cfg" | jq --argjson s "$svc" '.mqtt += {host: $s.data.host,
                port: $s.data.port, username: ($s.data.username // ""),
                password: ($s.data.password // "")}')
            log "MQTT from the Supervisor service: $(echo "$svc" | jq -r '.data.host'):$(echo "$svc" | jq -r '.data.port')"
        else
            log "no MQTT service available; status and rtl_433 MQTT output disabled"
        fi
    fi
    if [ "$(echo "$cfg" | jq -r '.readsb.lat // "null"')" = "null" ]; then
        if loc=$(curl -fsS -m 10 -H "Authorization: Bearer $SUPERVISOR_TOKEN" "$API/core/api/config"); then
            cfg=$(echo "$cfg" | jq --argjson l "$loc" '.readsb += {lat: $l.latitude, lon: $l.longitude}')
        fi
    fi
fi
umask 077
echo "$cfg" | jq '. + {state_file: "/data/state.json"} | .readsb.json_dir = "/run/readsb"' > "$CFG"
exec sdr-hopper --config "$CFG"
