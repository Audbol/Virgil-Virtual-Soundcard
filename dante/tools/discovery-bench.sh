#!/usr/bin/env bash
# discovery-bench.sh: the M2 acceptance run, our mDNS against released Virgil.
#
#   sudo tools/discovery-bench.sh [CHANNELS] [SECS]    default: 64 channels, 45 s
#
# Starts a Virgil peer in vd-b (4 transmit and 4 receive channels, clock
# leader) and our `discover` example in vd-a, which publishes device vd-a with
# CHANNELS transmit channels and lists what it finds. Then it routes Virgil's
# receive channels 1 and 2 to 01@vd-a and <CHANNELS>@vd-a, and channel 3 to
# 01@nobody as a control, and reads the routes back.
#
# Pass: discover lists virgil-b and its 8 chan instances, resolved; Virgil's
# rx 1 and 2 leave status 0x0001 (unresolved) for 0x0015 (resolved, flow
# refused: there is no flow control before M4) while rx 3 stays 0x0001.
# Results go to results/discovery-<time>/, with a capture of all mDNS traffic.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
CHANNELS=${1:-64}
SECS=${2:-45}
VERSION=${VERSION:-0.8.7}
OUT=$ROOT/results/discovery-$(date +%Y%m%d-%H%M%S)
mkdir -p "$OUT"

[ -x "peers/virgil-$VERSION/Virgil-$VERSION-linux-x86_64/virgild" ] || tools/virgil-peer.sh fetch
cargo build -q --release -p dante-net --example route --example discover
BIN=$ROOT/target/release/examples
LAST=$(printf '%02d' "$CHANNELS")

TCP=
stop() {
  [ -n "$TCP" ] && kill "$TCP" 2>/dev/null
  pkill -x virgild 2>/dev/null || true
}
trap 'stop; "$ROOT/tools/netns-pair.sh" down' EXIT
tools/netns-pair.sh down >/dev/null 2>&1 || true
tools/netns-pair.sh up >/dev/null

setsid tools/virgil-peer.sh run b 4 4 leader >"$OUT/virgil-b.log" 2>&1 </dev/null &
sleep 3
tcpdump -i vd-br -w "$OUT/mdns.pcap" -U udp port 5353 >/dev/null 2>&1 &
TCP=$!
sleep 1
ip netns exec vd-a "$BIN/discover" 10.77.0.1 vd-a "$CHANNELS" "$SECS" >"$OUT/discover-a.txt" 2>&1 &
DISC=$!
sleep 8
{
  echo "== before: virgil-b's receive channels"
  ip netns exec vd-a "$BIN/route" 10.77.0.2 10.77.0.2 0
  echo "== rx 1, 2 <- 01@vd-a, $LAST@vd-a; rx 3 <- 01@nobody (control)"
  ROUTE_WAIT_MS=100 ip netns exec vd-a "$BIN/route" "01@vd-a,$LAST@vd-a" 10.77.0.2 1
  ROUTE_WAIT_MS=100 ip netns exec vd-a "$BIN/route" 01@nobody 10.77.0.2 3
  for t in 1 3 10; do
    sleep "$t"
    echo "== after +${t}s"
    ip netns exec vd-a "$BIN/route" 10.77.0.2 10.77.0.2 0
  done
} >"$OUT/route.txt" 2>&1
wait "$DISC" || true
sleep 1

echo "=== what vd-a found at the end: devices and their chan instances"
awk '/^---/ {delete n; delete seen; k = 0}
     /^device/ {d = $2; if (!(d in seen)) {seen[d] = 1; order[++k] = d}}
     /^  chan/ {n[d]++}
     END {for (i = 1; i <= k; i++) printf "%-16s %3d chan\n", order[i], n[order[i]]}' \
  "$OUT/discover-a.txt"
echo "=== virgil-b's receive channels"
tail -5 "$OUT/route.txt"
echo "results in $OUT"
