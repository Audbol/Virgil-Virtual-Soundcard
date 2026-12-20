#!/usr/bin/env bash
# control-bench.sh: the M3 acceptance run. tools/arc-client.py, written from
# the facts, against our device and against released Virgil.
#
#   sudo tools/control-bench.sh [TX] [RX]     default: 4 x 4
#
# Starts a Virgil peer in vd-b (4 x 4, clock leader) and our `device` example
# in vd-a (device vd-a, TX x RX). Then, with captures running:
#   1. the client in vd-b checks our device: reads names, counts, info, tx and
#      rx pages, properties, the cmc control address and the heartbeat; routes
#      rx 1 to Virgil's tx 1, renames tx 1 and rx 1, clears, puts things back;
#   2. the client in vd-a does the same to Virgil, routing its rx 1 to our
#      tx 1.
# Pass: both client runs end "0 failed". Results go to
# results/control-<time>/, with a capture of ARC, cmc, conmon and mDNS.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
TX=${1:-4}
RX=${2:-4}
VERSION=${VERSION:-0.8.7}
OUT=$ROOT/results/control-$(date +%Y%m%d-%H%M%S)
mkdir -p "$OUT"

[ -x "peers/virgil-$VERSION/Virgil-$VERSION-linux-x86_64/virgild" ] || tools/virgil-peer.sh fetch
cargo build -q --release -p dante-net --example device
BIN=$ROOT/target/release/examples

TCP=
DEV=
stop() {
  [ -n "$DEV" ] && kill "$DEV" 2>/dev/null
  [ -n "$TCP" ] && kill "$TCP" 2>/dev/null
  pkill -x virgild 2>/dev/null || true
}
trap 'stop; "$ROOT/tools/netns-pair.sh" down' EXIT
tools/netns-pair.sh down >/dev/null 2>&1 || true
tools/netns-pair.sh up >/dev/null

tcpdump -i vd-br -w "$OUT/control.pcap" -U \
  'udp and (port 4440 or port 8700 or port 8702 or port 8708 or port 8800 or port 5353)' \
  >/dev/null 2>&1 &
TCP=$!
sleep 1
setsid tools/virgil-peer.sh run b 4 4 leader >"$OUT/virgil-b.log" 2>&1 </dev/null &
# The device stops on its own after SECS, withdrawing itself; the client
# runs take about 10 s each.
ip netns exec vd-a "$BIN/device" 10.77.0.1 vd-a "$TX" "$RX" "${SECS:-40}" >"$OUT/device-a.txt" 2>&1 &
DEV=$!
sleep 6

CLIENT="python3 $ROOT/tools/arc-client.py"
status=0
echo "=== client in vd-b -> our device vd-a"
ip netns exec vd-b $CLIENT 10.77.0.2 10.77.0.1 --write --source-from 10.77.0.2 \
  | tee "$OUT/client-ours.txt" || status=1
echo
echo "=== client in vd-a -> released Virgil virgil-b"
ip netns exec vd-a $CLIENT 10.77.0.1 10.77.0.2 --write --source-from 10.77.0.1 \
  | tee "$OUT/client-virgil.txt" || status=1
sleep 1

wait "$DEV" || status=1
DEV=
echo
echo "=== our device's log"
cat "$OUT/device-a.txt"
echo "results in $OUT"
exit $status
