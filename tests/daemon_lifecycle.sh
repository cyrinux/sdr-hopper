#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Process-level checks of the daemon with stub decoders:
#  1. SIGTERM stops everything within 4 s even if both decoders ignore TERM;
#  2. a radio that stops delivering buffers ends the process with status 2;
#  3. an rtl_433 option injection in mqtt.host is rejected at start (status 2).
# Usage: tests/daemon_lifecycle.sh <sdr-hopper binary>
set -u
BIN=${1:?sdr-hopper binary}
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
fail=0
ok() { echo "ok   $*"; }
bad() { echo "FAIL $*"; fail=1; }

printf '#!/bin/sh\ntrap "" TERM\ncat > /dev/null &\nwhile :; do sleep 0.05; done\n' > "$W/readsb"
printf '#!/bin/sh\ntrap "" TERM\nwhile :; do sleep 0.05; done\n' > "$W/rtl_433"
chmod +x "$W/readsb" "$W/rtl_433"
cat > "$W/cfg.json" <<JSON
{"mode":"adsb_only","readsb":{"path":"$W/readsb","json_dir":"$W/json"},
 "rtl433":{"path":"$W/rtl_433"},"http":{"port":0},"state_file":"$W/state.json"}
JSON

# 1. Shutdown time.
"$BIN" --config "$W/cfg.json" --radio sim:period=8 > "$W/log1" 2>&1 &
pid=$!
sleep 1.5
t0=$(date +%s%N)
kill -TERM "$pid"
wait "$pid"
rc=$?
ms=$(( ($(date +%s%N) - t0) / 1000000 ))
[ "$rc" -eq 0 ] && [ "$ms" -lt 4000 ] && ok "SIGTERM: exit $rc after $ms ms" || bad "SIGTERM: exit $rc after $ms ms"
pgrep -f "$W/" > /dev/null && bad "stub decoders left running" || ok "no decoder left running"
[ -s "$W/state.json" ] && ok "state saved on exit" || bad "state not saved on exit"

# 1b. Shutdown with the MQTT broker unreachable.
sed 's/"http":{"port":0}/"http":{"port":0},"mqtt":{"host":"127.0.0.1","port":1}/' "$W/cfg.json" > "$W/cfg_mq.json"
"$BIN" --config "$W/cfg_mq.json" --radio sim:period=8 > "$W/log1b" 2>&1 &
pid=$!
sleep 3
t0=$(date +%s%N)
kill -TERM "$pid"
wait "$pid"
rc=$?
ms=$(( ($(date +%s%N) - t0) / 1000000 ))
[ "$rc" -eq 0 ] && [ "$ms" -lt 4000 ] && ok "SIGTERM, broker down: exit $rc after $ms ms" \
    || bad "SIGTERM, broker down: exit $rc after $ms ms"

# 2. Radio loss: a 40-buffer capture ends after about 0.3 s.
head -c $((32768 * 40)) /dev/zero | tr '\0' '\177' > "$W/short.cu8"
printf '{"rate":2400000,"segments":[]}' > "$W/short.json"
timeout 30 "$BIN" --config "$W/cfg.json" --radio "file:$W/short" > "$W/log2" 2>&1
rc=$?
[ "$rc" -eq 2 ] && grep -q "radio stream ended" "$W/log2" && ok "radio loss: exit 2" \
    || { bad "radio loss: exit $rc"; tail -5 "$W/log2"; }

# 3. Option injection.
printf '{"mode":"adsb_only","mqtt":{"host":"b,retain=1"}}' > "$W/bad.json"
"$BIN" --config "$W/bad.json" > "$W/log3" 2>&1
rc=$?
[ "$rc" -eq 2 ] && grep -q "mqtt.host" "$W/log3" && ok "mqtt.host injection rejected" \
    || bad "mqtt.host injection: exit $rc"
exit $fail
