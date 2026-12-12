#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# ha-addon run.sh must turn hostile option values (backslashes, quotes,
# newlines, \n escapes, -e) into exactly the same JSON strings, under dash.
set -eu
HERE=$(cd "$(dirname "$0")/.." && pwd)
SH=${SH:-dash}
command -v "$SH" > /dev/null || SH=sh
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
cat > "$W/options.json" <<'JSON'
{"mode":"auto","readsb":{"extra_args":["-e","a\\nb","q\"uote"]},
 "rtl433":{"mqtt_base":"x\\y","extra_args":["\\c","%s%n"]},
 "mqtt":{"host":"","status_topic":"s"},
 "track":[{"model":"M\\\"x\n","burst_ms":150,"required":true}]}
JSON
cat > "$W/svc.json" <<'JSON'
{"data":{"host":"core-mosquitto","port":1883,"username":"u\\1","password":"p\"\\n%s"}}
JSON
# Fake Supervisor: curl is replaced by a function-free stub on PATH.
mkdir "$W/bin"
cat > "$W/bin/curl" <<STUB
#!/bin/sh
out=""; url=""
while [ \$# -gt 0 ]; do case "\$1" in -o) out=\$2; shift 2;; -H) [ "\$2" = "@$W/tmp/auth" ] && grep -q "Bearer t" "$W/tmp/auth" || exit 9; shift 2;; -*) [ "\$1" = -m ] && shift; shift;; *) url=\$1; shift;; esac; done
case "\$url" in */services/mqtt) cp "$W/svc.json" "\$out";; */core/api/config) printf '{"latitude":1.5,"longitude":-2.25}' > "\$out";; *) exit 22;; esac
STUB
chmod +x "$W/bin/curl"
PATH="$W/bin:$PATH" SUPERVISOR_TOKEN=t SDRH_OPTIONS="$W/options.json" SDRH_CONFIG="$W/cfg.json" \
    SDRH_TMP="$W/tmp" SDRH_DRY_RUN=1 "$SH" "$HERE/sdr_hopper/run.sh"
fail=0
check() {
    if jq -e "$1" "$W/cfg.json" > /dev/null; then echo "ok   $1"; else echo "FAIL $1"; fail=1; fi
}
check '.readsb.extra_args == ["-e","a\\nb","q\"uote"]'
check '.rtl433.mqtt_base == "x\\y" and .rtl433.extra_args == ["\\c","%s%n"]'
check '.track[0].model == "M\\\"x\n"'
check '.mqtt.host == "core-mosquitto" and .mqtt.username == "u\\1" and .mqtt.password == "p\"\\n%s"'
check '.readsb.lat == 1.5 and .readsb.lon == -2.25'
check '.http.bind == "0.0.0.0" and .state_file == "/data/state.json"'
check '.http.port == 8080 and .http.web_dir == "/usr/share/tar1090/html"'
[ ! -e "$W/tmp/svc.json" ] && [ ! -e "$W/tmp/auth" ] || { echo "FAIL credentials left on disk"; fail=1; }
# A failure after the token file is written (bad service JSON makes jq fail
# under set -e) must still remove the token and the credentials.
printf 'not json' > "$W/svc.json"
if PATH="$W/bin:$PATH" SUPERVISOR_TOKEN=t SDRH_OPTIONS="$W/options.json" SDRH_CONFIG="$W/cfg2.json" \
    SDRH_TMP="$W/tmp" SDRH_DRY_RUN=1 "$SH" "$HERE/sdr_hopper/run.sh" 2> /dev/null; then
    echo "FAIL bad service JSON accepted"; fail=1
fi
[ ! -e "$W/tmp/svc.json" ] && [ ! -e "$W/tmp/auth" ] \
    && echo "ok   token and credentials removed after a failure" \
    || { echo "FAIL credentials left on disk after a failure"; fail=1; }
exit $fail
