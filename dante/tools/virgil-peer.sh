#!/usr/bin/env bash
# virgil-peer.sh: released Virgil as a black-box reference peer, run inside one
# namespace of tools/netns-pair.sh. Only the release asset is used, never the
# Virgil source.
#
#   tools/virgil-peer.sh fetch                     download and verify the release
#   sudo tools/virgil-peer.sh run a TX RX [leader]  start virgild in vd-a (or b)
#
# Example, the baseline CPU bench (64 channels from vd-a to vd-b):
#
#   sudo tools/netns-pair.sh up
#   tools/virgil-peer.sh fetch
#   sudo tools/virgil-peer.sh run a 64 64 leader &   # PTP leader
#   sudo tools/virgil-peer.sh run b 64 64 &
#   (subscribe vd-b's receive channels to vd-a's transmit channels)
#   sudo PID=<virgild pid> tools/measure-pi.sh virgild 60 virgil-64ch-tx
#
# VERSION selects the release (default below). Each side runs from its own
# copy of the release folder, so their logs (virgild.log) stay apart.
set -euo pipefail

VERSION=${VERSION:-0.8.7}
REPO=https://github.com/Audbol/Virgil-Virtual-Soundcard/releases/download
ROOT=${PEERS:-peers}/virgil-$VERSION
ASSET=Virgil-$VERSION-linux-x86_64

fetch() {
  mkdir -p "$ROOT"
  cd "$ROOT"
  curl -fsSL -o "$ASSET.tar.gz" "$REPO/v$VERSION/$ASSET.tar.gz"
  curl -fsSL -o SHA256SUMS "$REPO/v$VERSION/SHA256SUMS"
  grep " \*\?$ASSET.tar.gz\$" SHA256SUMS | sed 's/ \*/  /' | sha256sum -c -
  tar -xzf "$ASSET.tar.gz"
  echo "Virgil $VERSION in $ROOT/$ASSET"
}

run() {
  local side=${1:?which side, a or b}
  local tx=${2:-8} rx=${3:-8} leader=${4:-}
  local release="$ROOT/$ASSET"
  [ -x "$release/virgild" ] || { echo "Run '$0 fetch' first." >&2; exit 1; }
  local dir="$ROOT/side-$side"
  rm -rf "$dir"
  cp -r "$release" "$dir"
  # Keys as documented in the release's virgil.conf.example.
  cat >"$dir/virgil.conf" <<EOF
[device]
name = virgil-$side
interface = eth0
sample_rate = ${RATE:-48000}
tx_channels = $tx
rx_channels = $rx
latency_us = 4000
tx_latency_us = 4000
tick_us = 1000
rt_priority = 80
clock = ptp
ports = standard
control_port = 0
enabled = true
shm_name = virgil-$side

[ptp]
master_capable = $([ "$leader" = leader ] && echo true || echo false)
EOF
  cd "$dir"
  exec ip netns exec "vd-$side" ./virgild -c virgil.conf
}

case "${1:-}" in
  fetch) fetch ;;
  run) shift; run "$@" ;;
  *)
    sed -n '2,19p' "$0"
    exit 1
    ;;
esac
