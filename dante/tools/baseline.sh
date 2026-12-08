#!/usr/bin/env bash
# baseline.sh: the M0 baseline, Virgil <-> Virgil on the netns bench.
#
#   sudo tools/baseline.sh [SECS] [COUNT ...]     default: 60 s; 8 32 64 channels
#
# For each channel count N it starts two Virgil peers (tools/virgil-peer.sh),
# vd-a as clock leader, routes all N channels both ways with the route tool,
# lets the flows settle, then measures both processes at once with
# tools/measure-pi.sh. Results go to results/baseline-<time>/: a measure-*
# folder per process, the peers' logs, and the routes before and after.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
SECS=${1:-60}
shift || true
COUNTS=${*:-8 32 64}
VERSION=${VERSION:-0.8.7}
OUT=$ROOT/results/baseline-$(date +%Y%m%d-%H%M%S)
mkdir -p "$OUT"

[ -x "peers/virgil-$VERSION/Virgil-$VERSION-linux-x86_64/virgild" ] || tools/virgil-peer.sh fetch
cargo build -q --release -p dante-net --example route
ROUTE=$ROOT/target/release/examples/route

pid_in() { # the virgild running in namespace vd-$1
  local p
  for p in $(pgrep -x virgild); do
    if [ "$(ip netns identify "$p")" = "vd-$1" ]; then
      echo "$p"
      return
    fi
  done
  echo "no virgild in vd-$1" >&2
  return 1
}

dropouts() { # dropouts in a virgild log; its rate-limited lines add "(N more ...)"
  local lines more
  lines=$(grep -c dropout "$1" || true)
  more=$({ grep dropout "$1" || true; } | sed -n 's/.*(\([0-9]*\) more.*/\1/p' | awk '{ s += $1 } END { print s + 0 }')
  echo $((lines + more))
}

stop() {
  pkill -x virgild 2>/dev/null || true
  sleep 1
}
trap 'stop; "$ROOT/tools/netns-pair.sh" down' EXIT

for n in $COUNTS; do
  stop
  tools/netns-pair.sh down
  tools/netns-pair.sh up >/dev/null
  setsid tools/virgil-peer.sh run a "$n" "$n" leader >"$OUT/virgil-a-${n}ch.log" 2>&1 </dev/null &
  sleep 2
  setsid tools/virgil-peer.sh run b "$n" "$n" >"$OUT/virgil-b-${n}ch.log" 2>&1 </dev/null &
  sleep 8 # vd-b follows vd-a's clock about 4 s after it starts

  ip netns exec vd-a "$ROUTE" 10.77.0.1 10.77.0.2 "$n" >"$OUT/routes-${n}ch.txt"
  ip netns exec vd-a "$ROUTE" 10.77.0.2 10.77.0.1 "$n" >>"$OUT/routes-${n}ch.txt"
  sleep 10

  # Virgil logs a dropout when its transmit falls behind; count those during
  # the measurement.
  declare -A before
  for side in a b; do
    before[$side]=$(dropouts "$OUT/virgil-$side-${n}ch.log")
  done
  cd "$OUT"
  measuring=()
  for side in a b; do
    PID=$(pid_in $side) IFACE=eth0 ip netns exec "vd-$side" \
      "$ROOT/tools/measure-pi.sh" virgild "$SECS" "virgil-$side-${n}ch" >/dev/null &
    measuring+=($!)
  done
  wait "${measuring[@]}" # not a bare wait: the peers are children too
  cd "$ROOT"
  for side in a b; do
    after=$(dropouts "$OUT/virgil-$side-${n}ch.log")
    echo "dropouts in virgild's log: $((after - before[$side]))" \
      >>"$OUT/measure-virgil-$side-${n}ch/summary.txt"
  done

  {
    ip netns exec vd-a "$ROUTE" 10.77.0.1 10.77.0.2 0
    ip netns exec vd-a "$ROUTE" 10.77.0.2 10.77.0.1 0
  } >"$OUT/routes-${n}ch-after.txt"
  connected=$(grep -c "status 0x0009" "$OUT/routes-${n}ch-after.txt" || true)
  echo "== $n channels each way: $connected of $((2 * n)) receive channels connected after the run"
  for side in a b; do
    echo "-- virgil-$side"
    grep -E "process CPU|system busy|ctx|InDatagrams|OutDatagrams|RcvbufErrors|dropout" \
      "$OUT/measure-virgil-$side-${n}ch/summary.txt"
  done
done
echo "Results in $OUT"
