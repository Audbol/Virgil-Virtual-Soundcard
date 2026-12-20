#!/usr/bin/env bash
# audio-bench.sh: the M4 acceptance runs, audio both ways with the `sine`
# example's test signal.
#
#   sudo tools/audio-bench.sh pair CH SECS [SINE_ARGS...]
#   sudo tools/audio-bench.sh virgil CH SECS [SINE_ARGS...]
#
# pair: two `sine` devices, vd-a and vd-b, each routed to the other's CH
#   channels (with ONEWAY=1 only vd-b receives, from vd-a). Each checks every
#   sample it receives; the last lines of a.log and b.log count late packets,
#   gaps, and wrong and silent samples. With --no-sine --no-check the CPU
#   figures are the library's alone.
# virgil: released Virgil in vd-b (clock leader) and one `sine` device in
#   vd-a, routed both ways. tools/alsa_sine.py plays the test signal into
#   Virgil's ALSA device for SECS - 16 s and records 10 s of what Virgil
#   receives from us, so both directions are checked. Virgil dithers what it
#   sends: about a quarter of its samples come one 24-bit step off ("near"),
#   and once the player stops it sends only dither. Sets up Virgil's ALSA
#   configuration (its setup-alsa.sh) if ~/.asoundrc lacks it.
# SECS is at least 20. CPU is measured from /proc over the middle of the
# run. Results go to results/audio-<mode>-<time>/. RATE=44100, 48000 (the
# default), 88200 or 96000 runs every device, Virgil and its ALSA player at
# that sample rate.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
MODE=$1
CH=$2
SECS=$3
shift 3
VERSION=${VERSION:-0.8.7}
export RATE=${RATE:-48000}
OUT=$ROOT/results/audio-$MODE-$(date +%Y%m%d-%H%M%S)
mkdir -p "$OUT"
cargo build -q --release -p dante-net --examples
BIN=$ROOT/target/release/examples

PIDS=()
stop() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  pkill -x virgild 2>/dev/null || true
}
trap 'stop; "$ROOT/tools/netns-pair.sh" down >/dev/null 2>&1 || true' EXIT
tools/netns-pair.sh down >/dev/null 2>&1 || true
tools/netns-pair.sh up >/dev/null

# cpu_over SECONDS NAME=PID...: each process's CPU use over SECONDS.
cpu_over() {
  local secs=$1 before=() i=0 t0 t1 after
  shift
  for np in "$@"; do before+=("$(awk '{print $14 + $15}' "/proc/${np#*=}/stat")"); done
  t0=$(date +%s.%N)
  sleep "$secs"
  t1=$(date +%s.%N)
  for np in "$@"; do
    after=$(awk '{print $14 + $15}' "/proc/${np#*=}/stat")
    awk -v n="${np%%=*}" -v b="${before[$i]}" -v a="$after" -v t0="$t0" -v t1="$t1" \
      -v hz="$(getconf CLK_TCK)" 'BEGIN { printf "cpu %s %.1f %%\n", n, 100 * (a - b) / hz / (t1 - t0) }'
    i=$((i + 1))
  done
}

case $MODE in
pair)
  ip netns exec vd-a "$BIN/sine" --rate "$RATE" "$@" 10.77.0.1 vd-a "$CH" "$CH" "$SECS" > "$OUT/a.log" 2>&1 &
  A=$!
  ip netns exec vd-b "$BIN/sine" --rate "$RATE" "$@" 10.77.0.2 vd-b "$CH" "$CH" "$SECS" > "$OUT/b.log" 2>&1 &
  B=$!
  PIDS+=("$A" "$B")
  sleep 3
  ip netns exec vd-a "$BIN/route" 10.77.0.1 10.77.0.2 > "$OUT/route-to-b.log"
  [ -n "${ONEWAY:-}" ] || ip netns exec vd-a "$BIN/route" 10.77.0.2 10.77.0.1 > "$OUT/route-to-a.log"
  sleep 5
  cpu_over $((SECS - 12)) vd-a="$A" vd-b="$B" | tee "$OUT/cpu.txt"
  wait "$A" "$B" || true
  echo "--- vd-a"; grep -E "^end|^flows:" "$OUT/a.log"
  echo "--- vd-b"; grep -E "^end|^flows:" "$OUT/b.log"
  ;;
virgil)
  REL=peers/virgil-$VERSION/Virgil-$VERSION-linux-x86_64
  [ -x "$REL/virgild" ] || tools/virgil-peer.sh fetch
  grep -q "Virgil portable" ~/.asoundrc 2>/dev/null || sh "$REL/setup-alsa.sh"
  tools/virgil-peer.sh run b "$CH" "$CH" leader > "$OUT/virgil.log" 2>&1 &
  PIDS+=("$!")
  sleep 6
  ip netns exec vd-a "$BIN/sine" --rate "$RATE" "$@" 10.77.0.1 vd-a "$CH" "$CH" "$SECS" > "$OUT/a.log" 2>&1 &
  A=$!
  PIDS+=("$A")
  sleep 3
  ip netns exec vd-a "$BIN/route" 10.77.0.1 10.77.0.2 > "$OUT/route-to-virgil.log"
  ip netns exec vd-a "$BIN/route" 10.77.0.2 10.77.0.1 > "$OUT/route-from-virgil.log"
  export VIRGIL_SHM_NAME=virgil-b
  python3 tools/alsa_sine.py play virgil "$CH" $((SECS - 16)) > "$OUT/alsa-play.log" 2>&1 &
  PIDS+=("$!")
  sleep 6
  V=$(pgrep -x virgild | head -1)
  cpu_over 10 ours="$A" virgild="$V" > "$OUT/cpu.txt" &
  C=$!
  python3 tools/alsa_sine.py record virgil "$CH" 10 > "$OUT/alsa-record.log" 2>&1
  wait "$C" || true
  cat "$OUT/cpu.txt"
  wait "$A" || true
  echo "--- ours (Virgil to us)"; grep -E "^end|^flows:" "$OUT/a.log"
  echo "--- Virgil (us to Virgil)"; cat "$OUT/alsa-play.log" "$OUT/alsa-record.log" | grep -v "every sample right"
  grep -E "no longer needed|Reusing|timeout" "$OUT/virgil.log" | head -5 || true
  ;;
*)
  echo "usage: audio-bench.sh pair|virgil CH SECS [SINE_ARGS...]" >&2
  exit 2
  ;;
esac
