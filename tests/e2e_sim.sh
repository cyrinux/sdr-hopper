#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Offline end-to-end test (PLAN 5.2): the daemon with the simulated radio,
# stock readsb and rtl_433, and a local mosquitto. Needs sdr-hopper, readsb,
# rtl_433, mosquitto, mosquitto_sub, curl and python3 in PATH (or SDRH_BIN).
# Usage: tests/e2e_sim.sh [seconds]
set -eu
DUR=${1:-240}
BIN=${SDRH_BIN:-sdr-hopper}
W=$(mktemp -d)
MQ_PORT=${MQ_PORT:-18831}
HTTP_PORT=${HTTP_PORT:-18081}
# The bundled map (tar1090) in the container images; checked through an
# emulated Home Assistant ingress when present.
WEB_DIR=${WEB_DIR:-/usr/share/tar1090/html}
[ -f "$WEB_DIR/index.html" ] || WEB_DIR=""
INGRESS_CHECK=${INGRESS_CHECK:-$(dirname "$0")/ingress_check.py}
cleanup() {
    [ -n "${DPID:-}" ] && kill "$DPID" 2>/dev/null || true
    [ -n "${SPID:-}" ] && kill "$SPID" 2>/dev/null || true
    [ -n "${MPID:-}" ] && kill "$MPID" 2>/dev/null || true
    wait 2>/dev/null || true
    [ -n "${KEEP:-}" ] || rm -rf "$W"
}
trap cleanup EXIT INT TERM

printf 'listener %s 127.0.0.1\nallow_anonymous true\n' "$MQ_PORT" > "$W/mosq.conf"
cat > "$W/cfg.json" <<JSON
{"mode":"auto","readsb":{"json_dir":"$W/json","beast_port":31006},
 "mqtt":{"host":"127.0.0.1","port":$MQ_PORT},
 "rtl433":{"mqtt_base":"rtl_433/e2e"},
 "track":[{"model":"Emax-W6","id":1428,"burst_ms":110}],
 "learner":{"period_min_s":4},
 "http":{"port":$HTTP_PORT,"web_dir":"$WEB_DIR"},"state_file":"$W/state.json"}
JSON

mosquitto -c "$W/mosq.conf" > "$W/mosq.log" 2>&1 &
MPID=$!
sleep 0.5
mosquitto_sub -p "$MQ_PORT" -t 'rtl_433/#' -t 'sdr_hopper/#' -t 'homeassistant/#' -v \
    > "$W/sub.log" 2>&1 &
SPID=$!
"$BIN" --config "$W/cfg.json" \
    --radio "sim:period=8,jitter=0.02,miss=0.3,burst_ms=110,seed=1,log=$W/sim.log" \
    > "$W/daemon.log" 2>&1 &
DPID=$!

LOCK_STATUS=""
i=0
while [ $i -lt "$DUR" ]; do
    sleep 1
    i=$((i + 1))
    if [ -z "$LOCK_STATUS" ]; then
        S=$(curl -sf "http://127.0.0.1:$HTTP_PORT/status" || true)
        case "$S" in *'"mode":"locked"'*)
            LOCK_STATUS=$S
            echo "$S" > "$W/lock_status.json"
            echo "locked after ${i} s" ;;
        esac
    fi
done
curl -sf "http://127.0.0.1:$HTTP_PORT/status" > "$W/end_status.json"
date +%s.%N > "$W/end_wall"
# readsb replaces aircraft.json (rename) every second: read the content and
# the mtime through one open file so both belong to the same write.
python3 - "$W/json/aircraft.json" "$W/aircraft.json" "$W/aircraft_mtime" <<'PY'
import os, sys
with open(sys.argv[1], "rb") as f:
    data = f.read()
    mtime = os.fstat(f.fileno()).st_mtime
open(sys.argv[2], "wb").write(data)
open(sys.argv[3], "w").write(f"{mtime}\n")
PY
if [ -n "$WEB_DIR" ]; then
    python3 "$INGRESS_CHECK" "$HTTP_PORT" > "$W/ingress.log" 2>&1 && echo 0 > "$W/ingress_rc" || echo 1 > "$W/ingress_rc"
    cat "$W/ingress.log"
fi
kill "$DPID"
wait "$DPID" || true
DPID=""

python3 - "$W" <<'PY'
import json, sys, re
w = sys.argv[1]
fails = []
def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        fails.append(what)
try:
    lock = json.load(open(f"{w}/lock_status.json"))
except OSError:
    lock = None
end = json.load(open(f"{w}/end_status.json"))
check(lock is not None and lock["uptime_s"] <= 100, "locked within 100 s (12 periods)")
dev = end["devices"][0]
check(abs(dev["period_s"] - 8.0) <= 0.05, f"period {dev['period_s']:.4f} s within 8.00 +/- 0.05")
lock_t = None
if lock:
    lock_t = float(open(f"{w}/end_wall").read()) - (end["uptime_s"] - lock["uptime_s"])
sent = [json.loads(l) for l in open(f"{w}/sim.log")]
events = []
times_ok = True
for line in open(f"{w}/sub.log"):
    if line.startswith("rtl_433/e2e/events "):
        e = json.loads(line.split(" ", 1)[1])
        if e.get("model") == "Emax-W6":
            events.append(e)
            times_ok &= bool(re.fullmatch(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", e["time"]))
check(len(events) > 0 and times_ok, f"{len(events)} MQTT events with model Emax-W6 and wall-clock time")
if lock_t:
    end_t = float(open(f"{w}/end_wall").read()) - 2.0
    tx = [s for s in sent if s["sent"] and lock_t + 1.0 < s["t_wall"] < end_t]
    import datetime
    dec = 0
    for s in tx:
        if any(abs(datetime.datetime.strptime(e["time"], "%Y-%m-%d %H:%M:%S").timestamp() - s["t_wall"]) < 2.5 for e in events):
            dec += 1
    ratio = dec / len(tx) if tx else 0
    check(ratio >= 0.95, f"after lock decoded {dec}/{len(tx)} transmitted slots ({ratio:.3f} >= 0.95)")
    b1090 = end["radio"]["buffers_1090"] - lock["radio"]["buffers_1090"]
    btot = end["radio"]["buffers"] - lock["radio"]["buffers"]
    duty = b1090 / btot if btot else 0
    check(duty >= 0.90, f"1090 duty after lock {duty:.3f} >= 0.90")
ac = json.load(open(f"{w}/aircraft.json"))
mtime = float(open(f"{w}/aircraft_mtime").read())
check(abs(ac["now"] - mtime) <= 0.5, f"aircraft.json now - write time {ac['now'] - mtime:+.3f} s within 0.5 s")
frames = None
for line in open(f"{w}/daemon.log"):
    m = re.search(r"sim: (\d+) Mode S frames sent while on 1090", line)
    if m:
        frames = int(m.group(1))
if frames:
    check(ac["messages"] >= 0.95 * frames, f"readsb messages {ac['messages']} vs {frames} frames sent on 1090")
r = end["radio"]
check(r["dropped_1090"] == 0 and r["dropped_433"] == 0, "no dropped buffers")
ch = end["children"]
check(ch["readsb"]["restarts"] == 0 and ch["rtl_433"]["restarts"] == 0, "no child restarts")
disc = sum(1 for l in open(f"{w}/sub.log") if l.startswith("homeassistant/"))
check(disc >= 10, f"{disc} discovery documents published")
try:
    rc = int(open(f"{w}/ingress_rc").read())
    check(rc == 0, "map through the emulated ingress (see above)")
except FileNotFoundError:
    print("skip map through ingress: no web dir (set WEB_DIR)")
sys.exit(1 if fails else 0)
PY
