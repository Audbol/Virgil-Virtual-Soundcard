#!/usr/bin/env bash
# netns-pair.sh: two network namespaces on one bridge, so two Dante endpoints
# can talk to each other on a single Linux machine, with tcpdump on the bridge.
#
#   sudo tools/netns-pair.sh up              create vd-a (10.77.0.1) and vd-b (10.77.0.2)
#   sudo tools/netns-pair.sh run a CMD ...   run CMD inside vd-a (or b)
#   sudo tools/netns-pair.sh capture FILE    tcpdump the bridge into FILE until Ctrl-C
#   sudo tools/netns-pair.sh status          show addresses and routes
#   sudo tools/netns-pair.sh down            remove both namespaces and the bridge
#
# Each namespace has one interface, eth0, with a multicast route, so mDNS
# (224.0.0.251), PTP (224.0.1.129) and conmon (224.0.0.231/233) reach the other
# side. The bridge does not snoop multicast, so every group floods to both.
set -euo pipefail

BRIDGE=vd-br
SUBNET=10.77.0

need_root() {
  if [ "$(id -u)" -ne 0 ]; then
    echo "Run as root (sudo)." >&2
    exit 1
  fi
}

up() {
  need_root
  if ip link show "$BRIDGE" >/dev/null 2>&1; then
    echo "$BRIDGE already exists; run '$0 down' first." >&2
    exit 1
  fi
  ip link add "$BRIDGE" type bridge
  echo 0 >"/sys/class/net/$BRIDGE/bridge/multicast_snooping"
  ip link set "$BRIDGE" up
  # If br_netfilter is loaded, keep iptables out of bridged traffic.
  if [ -e /proc/sys/net/bridge/bridge-nf-call-iptables ]; then
    sysctl -q -w net.bridge.bridge-nf-call-iptables=0
  fi
  # Big socket buffers, as Virgil asks for on the real network. These two are
  # global: a namespace may not set them.
  sysctl -q -w net.core.rmem_max=4194304 net.core.wmem_max=4194304

  local index=1
  for side in a b; do
    local ns="vd-$side"
    ip netns add "$ns"
    ip link add "vd-$side-host" type veth peer name eth0 netns "$ns"
    ip link set "vd-$side-host" master "$BRIDGE" up
    ip -n "$ns" link set lo up
    ip -n "$ns" addr add "$SUBNET.$index/24" dev eth0
    ip -n "$ns" link set eth0 up
    ip -n "$ns" route add 224.0.0.0/4 dev eth0
    index=$((index + 1))
  done
  echo "vd-a: $SUBNET.1   vd-b: $SUBNET.2   bridge: $BRIDGE"
}

down() {
  need_root
  for side in a b; do
    ip netns pids "vd-$side" 2>/dev/null | xargs -r kill || true
    ip netns del "vd-$side" 2>/dev/null || true
    ip link del "vd-$side-host" 2>/dev/null || true
  done
  ip link del "$BRIDGE" 2>/dev/null || true
}

run() {
  need_root
  local side=${1:?which side, a or b}
  shift
  exec ip netns exec "vd-$side" "$@"
}

capture() {
  need_root
  local file=${1:?output .pcap file}
  exec tcpdump -i "$BRIDGE" -U -s 0 -w "$file"
}

status() {
  for side in a b; do
    echo "== vd-$side"
    ip -n "vd-$side" -br addr
    ip -n "vd-$side" route
  done
}

case "${1:-}" in
  up) up ;;
  down) down ;;
  run) shift; run "$@" ;;
  capture) shift; capture "$@" ;;
  status) status ;;
  *)
    sed -n '2,13p' "$0"
    exit 1
    ;;
esac
