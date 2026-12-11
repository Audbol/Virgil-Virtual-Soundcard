#!/usr/bin/env bash
# virgil-e2e.sh: two Virgil daemons built against virgil-dante
# (tools/build-virgil) on the netns bench, A (10.77.0.1) and B (10.77.0.2,
# Virgil's PTP leader). B's receive channels 1-2 are routed to A's transmit
# channels 1-2 with our `route` example; Virgil's tone tool plays into A and
# listens on B. B then restarts and must route those channels again by
# itself (its routes file), and a controller sets B's latency, which must move
# where B's audio plays. Then tools/arc-client.py checks A as a controller would,
# renaming two channels and back, and Virgil's control panel scans the network.
#
#   sudo tools/virgil-e2e.sh BUILD_DIR [SECS]
#
# BUILD_DIR holds virgild, virgil_tone, vd_tone and capi_smoke; `route` comes from
# target/release/examples (cargo build --release -p dante-net --examples).
# Needs tools/netns-pair.sh up. Logs go to results/virgil-e2e-<time>/.
set -u
build=$(cd "$1" && pwd)
secs=${2:-10}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
route=$ROOT/target/release/examples/route
out=$ROOT/results/virgil-e2e-$(date +%Y%m%d-%H%M%S)
mkdir -p "$out/home-a" "$out/home-b"
pids=()
cleanup() { kill "${pids[@]}" 2>/dev/null; wait 2>/dev/null; }
trap cleanup EXIT

conf() {  # name shm leader
  cat >"$out/$1.conf" <<CONF
[device]
name = $1
shm_name = $2
sample_rate = 48000
tx_channels = 8
rx_channels = 8
latency_us = 4000
tx_latency_us = 4000
control_port = 8480
lock_memory = false
[ptp]
master_capable = $3
CONF
}
conf VirgilA vd-e2e-a false
conf VirgilB vd-e2e-b true
HOME=$out/home-a VIRGIL_DANTE_STATE_DIR=$out/state-a ip netns exec vd-a "$build/virgild" -c "$out/VirgilA.conf" -i eth0 >"$out/a.log" 2>&1 &
pids+=($!)
# B keeps time as Dante devices do, in seconds since power-on: A steps its
# clock by decades when it follows B, as Virgil does on a real Dante network.
start_b() {  # log
  HOME=$out/home-b VIRGIL_DANTE_STATE_DIR=$out/state-b VIRGIL_TEST_PTP_EPOCH_S=1000 ip netns exec vd-b "$build/virgild" -c "$out/VirgilB.conf" -i eth0 >"$out/$1" 2>&1 &
  b=$!
  pids+=($b)
}
start_b b.log
# vd_tone plays into A from before that step (the shop check starts it so).
sleep 0.5
VIRGIL_SHM_NAME=vd-e2e-a ip netns exec vd-a "$build/vd_tone" play 180 >"$out/vd-tone-play.log" 2>&1 &
pids+=($!)

echo "waiting for A to follow B's clock and step to it..."
for _ in $(seq 60); do
  grep -q "stepped clock" "$out/a.log" 2>/dev/null && break
  sleep 0.5
done
# Virgil's virgil_tone, unlike vd_tone, does not follow a clock step: it
# starts once A is on B's timeline.
sleep 3
grep -E "virgil-dante|ptp|follow|master|error|Error" "$out/a.log" "$out/b.log" | head -20

echo "--- A's audio stays muted until its clock has stepped to B's"
# A Dante device mutes until its clock locks; so does ours, or B would
# get A's packets stamped 57 years off.
step=$(grep -n -m1 "stepped clock" "$out/a.log" | cut -d: -f1)
unmuted=$(grep -n -m1 "audio unmuted" "$out/a.log" | cut -d: -f1)
grep -E "audio (stays )?(un)?muted|stepped clock" "$out/a.log" | head -5
if [ -z "$step" ] || [ -z "$unmuted" ] || [ "$unmuted" -lt "$step" ]; then
  echo "FAIL: A did not stay muted until its clock step (step at line ${step:-none}, unmuted at line ${unmuted:-none})"
  muting=1
fi
grep -q "audio unmuted" "$out/b.log" || { echo "FAIL: B, leading, did not unmute"; muting=1; }

echo "--- route B rx 1-2 <- A tx 1-2"
ip netns exec vd-a "$route" 10.77.0.1 10.77.0.2 2 1 | tee "$out/route.log"

echo "--- tone A -> B"
VIRGIL_SHM_NAME=vd-e2e-a ip netns exec vd-a "$build/virgil_tone" play $((secs + 2)) >"$out/tone-play.log" 2>&1 &
tone=$!
pids+=($tone)
sleep 1
VIRGIL_SHM_NAME=vd-e2e-b ip netns exec vd-b "$build/virgil_tone" listen "$secs" | tee "$out/tone-listen.log"
status=${PIPESTATUS[0]}
[ "${muting:-0}" = 0 ] || status=1

echo "--- vd_tone (the shop check's signal) A -> B, every receive channel of B, started before A's clock step"
wait "$tone"  # its 1 kHz would mix into channel 1, for 40 ms more
sleep 1
VIRGIL_SHM_NAME=vd-e2e-b ip netns exec vd-b "$build/vd_tone" listen 4 | tee "$out/vd-tone-listen.log"
cat "$out/vd-tone-play.log"
grep -q "tx 2 of vd_tone" "$out/vd-tone-listen.log" || { echo "FAIL: no vd_tone across the clock step"; status=1; }

echo "--- B restarts: it routes its receive channels again by itself"
cat "$out/state-b/VirgilB.routes"
kill "$b"
wait "$b" 2>/dev/null
start_b b2.log
# A follows B's new timeline (it starts at 1000 s again) with a second step.
for _ in $(seq 60); do
  [ "$(grep -c "stepped clock" "$out/a.log")" -ge 2 ] && break
  sleep 0.5
done
# ... and mutes from the jump until it has locked again.
for _ in $(seq 20); do
  [ "$(grep -c "audio unmuted" "$out/a.log")" -ge 2 ] && break
  sleep 0.5
done
sleep 1
grep -E "receive route|stepped clock|audio (un)?muted" "$out/b2.log"
grep -E "audio (un)?muted|stepped clock" "$out/a.log" | tail -4
[ "$(grep -c "audio unmuted" "$out/a.log")" -ge 2 ] || { echo "FAIL: A did not unmute after B's restart"; status=1; }
grep -q "2 receive route(s) restored" "$out/b2.log" || { echo "FAIL: B did not restore its 2 routes"; status=1; }
VIRGIL_SHM_NAME=vd-e2e-b ip netns exec vd-b "$build/vd_tone" listen 4 | tee "$out/vd-tone-listen-restart.log"
grep -q "tx 2 of vd_tone" "$out/vd-tone-listen-restart.log" || { echo "FAIL: no vd_tone after B restarted"; status=1; }

echo "--- a controller sets B's latency from 4 to 10 ms: B plays A's audio 6 ms (288 frames) later"
# Virgil's rings: a frame stamped w plays at w + the receive latency, also
# after Dante Controller changes it (docs/protocol-facts.md section 5).
ip netns exec vd-a python3 "$ROOT/tools/arc-client.py" 10.77.0.1 10.77.0.2 --latency 10000 >"$out/arc-latency.log" 2>&1 \
  || { echo "FAIL: arc-client against B with --latency"; grep FAIL "$out/arc-latency.log" | head -5; status=1; }
grep -E "0x1101|latency read back" "$out/arc-latency.log"
sleep 1
grep "latency" "$out/b2.log" | tail -1
VIRGIL_SHM_NAME=vd-e2e-b ip netns exec vd-b "$build/vd_tone" listen 4 | tee "$out/vd-tone-listen-latency.log"
click() { grep -m1 "^rx  1 .*tx 1 of vd_tone" "$1" | sed -n 's/.*click +\([0-9]*\) frames.*/\1/p'; }
before=$(click "$out/vd-tone-listen-restart.log")
after=$(click "$out/vd-tone-listen-latency.log")
echo "click before ${before:-none}, after ${after:-none} frames"
if [ -z "$before" ] || [ -z "$after" ] || [ "$after" -ne $((before + 288)) ]; then
  echo "FAIL: B's click did not move 288 frames later with its latency"
  status=1
fi
# Kept for B's next start, with Virgil's own 4 ms it replaced.
cat "$out/state-b/VirgilB.routes"
grep -qP '^latency\t10000000\t4000000\r?$' "$out/state-b/VirgilB.routes" || { echo "FAIL: B did not keep its new latency"; status=1; }

echo "--- B's receive channels as A sees them"
ip netns exec vd-a "$route" 10.77.0.1 10.77.0.2 0 | head -4

echo "--- network scan from A (vg_dante_network_scan via Virgil's control panel)"
ip netns exec vd-a curl -s http://127.0.0.1:8480/api/network >/dev/null
sleep 4
ip netns exec vd-a curl -s http://127.0.0.1:8480/api/network | tee "$out/network.json" | head -c 1500
echo

echo "--- a controller's checks against A, renaming tx 1 and rx 1 and back"
ip netns exec vd-b python3 "$ROOT/tools/arc-client.py" 10.77.0.2 10.77.0.1 --write --source-from 10.77.0.2   >"$out/arc-client.log" 2>&1
echo "arc-client exit $?: $(grep -c PASS "$out/arc-client.log") PASS, $(grep -c FAIL "$out/arc-client.log") FAIL"
grep FAIL "$out/arc-client.log" | head -5
sleep 1
grep "renamed" "$out/a.log"

echo "--- diagnostics"
for ns in vd-a vd-b; do
  ip netns exec $ns curl -s http://127.0.0.1:8480/api/diagnostics >"$out/diagnostics-$ns.json"
  python3 - "$out/diagnostics-$ns.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
for e in reversed(d.get("events", [])):
    print("  [%s] %s" % (e["kind"], e["text"]))
print("  dropouts in the last hour:", d.get("dropouts_last_hour"))
PY
done
echo "results: $out"
exit "$status"
